//! Plivo Audio Streaming adapter.
//!
//! Wire facts (Plivo docs): Answer URL returns XML with a `<Stream>`
//! element whose text content is the wss URL; the WebSocket carries
//! JSON events — `start`, `media` (base64 μ-law by default), `dtmf`,
//! `stop`, `playedStream`, `clearedAudio` inbound, and `playAudio`,
//! `clearAudio`, `checkpoint`, `sendDTMF` outbound. Requests are
//! signed with V3: HMAC-SHA256 of `url + nonce`, base64, in
//! `X-Plivo-Signature-V3` (comma-separated during key rotation).

use crate::{constant_time_eq, CallCommand, CallEvent, TelephonyError};
use base64::{engine::general_purpose::STANDARD as B64, Engine};
use hmac::{Hmac, Mac};
use sha2::Sha256;

type HmacSha256 = Hmac<Sha256>;

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// Answer-URL response: start a bidirectional μ-law stream to `wss_url`.
pub fn answer_xml(wss_url: &str) -> String {
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<Response><Stream bidirectional=\"true\" contentType=\"audio/x-mulaw;rate=8000\">{}</Stream></Response>",
        xml_escape(wss_url)
    )
}

/// Verify a Plivo V3 signature. `signature_header` may contain several
/// comma-separated signatures during key rotation; any match passes.
/// The signed content is `url + nonce`, keyed with the auth token.
pub fn verify_v3_signature(
    url: &str,
    nonce: &str,
    signature_header: &str,
    auth_token: &str,
) -> Result<(), TelephonyError> {
    let mut mac = HmacSha256::new_from_slice(auth_token.as_bytes())
        .map_err(|_| TelephonyError::BadSignature)?;
    mac.update(url.as_bytes());
    mac.update(nonce.as_bytes());
    let expected = B64.encode(mac.finalize().into_bytes());
    for candidate in signature_header.split(',') {
        if constant_time_eq(candidate.trim().as_bytes(), expected.as_bytes()) {
            return Ok(());
        }
    }
    Err(TelephonyError::BadSignature)
}

/// Compute a V3 signature (used by tests and the fake driver).
pub fn sign_v3(url: &str, nonce: &str, auth_token: &str) -> String {
    let mut mac = HmacSha256::new_from_slice(auth_token.as_bytes()).expect("hmac key");
    mac.update(url.as_bytes());
    mac.update(nonce.as_bytes());
    B64.encode(mac.finalize().into_bytes())
}

fn get_str<'a>(v: &'a serde_json::Value, path: &[&str]) -> Option<&'a str> {
    let mut cur = v;
    for key in path {
        cur = cur.get(key)?;
    }
    cur.as_str()
}

/// Parse one inbound Plivo WebSocket JSON message.
pub fn parse_event(json: &str) -> Result<CallEvent, TelephonyError> {
    let v: serde_json::Value =
        serde_json::from_str(json).map_err(|e| TelephonyError::Malformed(e.to_string()))?;
    match get_str(&v, &["event"]) {
        Some("start") => Ok(CallEvent::Started {
            call_id: get_str(&v, &["start", "callId"])
                .or_else(|| get_str(&v, &["start", "call_id"]))
                .unwrap_or_default()
                .to_string(),
            from: get_str(&v, &["start", "from"])
                .unwrap_or_default()
                .to_string(),
            to: get_str(&v, &["start", "to"])
                .unwrap_or_default()
                .to_string(),
        }),
        Some("media") => {
            let payload = get_str(&v, &["media", "payload"])
                .ok_or_else(|| TelephonyError::Malformed("media without payload".into()))?;
            let bytes = B64
                .decode(payload)
                .map_err(|e| TelephonyError::Malformed(e.to_string()))?;
            let pcm8 = va_audio::mulaw_decode_frame(&bytes);
            Ok(CallEvent::Media {
                pcm16: va_audio::resample_8k_to_16k(&pcm8),
            })
        }
        Some("dtmf") => {
            let digit = get_str(&v, &["dtmf", "digit"])
                .and_then(|s| s.chars().next())
                .ok_or_else(|| TelephonyError::Malformed("dtmf without digit".into()))?;
            Ok(CallEvent::Dtmf(digit))
        }
        Some("playedStream") => Ok(CallEvent::PlaybackDone {
            marker: get_str(&v, &["name"]).unwrap_or_default().to_string(),
        }),
        Some("clearedAudio") => Ok(CallEvent::Cleared),
        Some("stop") => Ok(CallEvent::Stopped {
            reason: get_str(&v, &["stop", "reason"])
                .unwrap_or("stopped")
                .to_string(),
        }),
        other => Err(TelephonyError::Malformed(format!(
            "unknown plivo event: {other:?}"
        ))),
    }
}

/// Encode one outbound command as a Plivo WebSocket JSON message.
pub fn encode_command(cmd: &CallCommand) -> String {
    match cmd {
        CallCommand::PlayAudio { pcm16 } => {
            let pcm8 = va_audio::resample_16k_to_8k(pcm16);
            let mulaw = va_audio::mulaw_encode_frame(&pcm8);
            serde_json::json!({
                "event": "playAudio",
                "media": {
                    "contentType": "audio/x-mulaw",
                    "sampleRate": 8000,
                    "payload": B64.encode(mulaw),
                }
            })
            .to_string()
        }
        CallCommand::ClearAudio => serde_json::json!({ "event": "clearAudio" }).to_string(),
        CallCommand::Checkpoint { marker } => {
            serde_json::json!({ "event": "checkpoint", "name": marker }).to_string()
        }
        CallCommand::SendDtmf(digits) => {
            serde_json::json!({ "event": "sendDTMF", "dtmf": digits }).to_string()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn answer_xml_streams_mulaw_to_wss_url() {
        let xml = answer_xml("wss://example.com/ws/plivo?x=1&y=2");
        assert!(xml.contains("<Stream bidirectional=\"true\""));
        assert!(xml.contains("audio/x-mulaw;rate=8000"));
        assert!(xml.contains("x=1&amp;y=2")); // escaped
    }

    #[test]
    fn v3_signature_verifies_and_rejects_tampering() {
        let url = "https://example.com/ws/plivo";
        let sig = sign_v3(url, "nonce-123", "test-auth-token");
        assert!(verify_v3_signature(url, "nonce-123", &sig, "test-auth-token").is_ok());
        assert_eq!(
            verify_v3_signature(url, "nonce-999", &sig, "test-auth-token"),
            Err(TelephonyError::BadSignature)
        );
        assert_eq!(
            verify_v3_signature(url, "nonce-123", &sig, "wrong-token"),
            Err(TelephonyError::BadSignature)
        );
        // Key rotation: comma-separated signatures, one valid.
        let rotated = format!("old-sig,{sig}");
        assert!(verify_v3_signature(url, "nonce-123", &rotated, "test-auth-token").is_ok());
    }

    #[test]
    fn media_event_decodes_mulaw_to_16k_pcm() {
        let pcm8 = vec![4000i16; 160];
        let payload = B64.encode(va_audio::mulaw_encode_frame(&pcm8));
        let json =
            format!(r#"{{"event":"media","media":{{"payload":"{payload}","track":"inbound"}}}}"#);
        match parse_event(&json).unwrap() {
            CallEvent::Media { pcm16 } => {
                assert_eq!(pcm16.len(), 320);
                assert!(pcm16[0] > 3000);
            }
            other => panic!("expected media, got {other:?}"),
        }
    }

    #[test]
    fn start_dtmf_stop_events_parse() {
        let start = parse_event(
            r#"{"event":"start","start":{"callId":"call-42","from":"+919876543210","to":"+918047123456"}}"#,
        )
        .unwrap();
        assert_eq!(
            start,
            CallEvent::Started {
                call_id: "call-42".into(),
                from: "+919876543210".into(),
                to: "+918047123456".into()
            }
        );
        assert_eq!(
            parse_event(r#"{"event":"dtmf","dtmf":{"digit":"5"}}"#).unwrap(),
            CallEvent::Dtmf('5')
        );
        assert!(matches!(
            parse_event(r#"{"event":"stop","stop":{"reason":"hangup"}}"#).unwrap(),
            CallEvent::Stopped { .. }
        ));
        assert!(parse_event(r#"{"event":"bogus"}"#).is_err());
        assert!(parse_event("not json").is_err());
    }

    #[test]
    fn play_audio_command_roundtrips_through_media_parse() {
        let pcm16 = vec![5000i16; 320];
        let wire = encode_command(&CallCommand::PlayAudio { pcm16 });
        // playAudio payload is μ-law; feed it back as an inbound media event.
        let v: serde_json::Value = serde_json::from_str(&wire).unwrap();
        assert_eq!(v["event"], "playAudio");
        let payload = v["media"]["payload"].as_str().unwrap();
        let inbound = format!(r#"{{"event":"media","media":{{"payload":"{payload}"}}}}"#);
        match parse_event(&inbound).unwrap() {
            CallEvent::Media { pcm16 } => assert!(pcm16[0] > 4000),
            other => panic!("expected media, got {other:?}"),
        }
        assert!(encode_command(&CallCommand::ClearAudio).contains("clearAudio"));
    }
}
