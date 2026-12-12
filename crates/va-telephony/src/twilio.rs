//! Twilio Media Streams adapter (PR11).
//!
//! Why Twilio exists here: Indian DIDs (Plivo/Exotel) require business
//! KYC documents, which a college project does not have. Twilio's
//! trial needs only name/email/phone and includes a trial number, so
//! a real-phone demo is possible on a US trial number.
//!
//! Protocol (Twilio Media Streams docs, verified 2026-12-12):
//! - Voice webhook returns TwiML `<Connect><Stream url="wss://…"/>`
//!   for a bidirectional stream (`<Start>` would be listen-only).
//! - Inbound WS JSON: `connected`, `start` (streamSid, callSid,
//!   accountSid, tracks, customParameters, mediaFormat always
//!   audio/x-mulaw 8000Hz mono), `media` (base64 μ-law payload),
//!   `dtmf`, `mark`, `stop`.
//! - Outbound WS JSON: `media` (base64 μ-law), `mark`, `clear`
//!   (barge-in flush). Outbound DTMF is not supported by Twilio.
//! - Webhook auth: `X-Twilio-Signature` = base64(HMAC-SHA1(auth
//!   token, full URL + POST params sorted by name, key+value
//!   concatenated)).

use base64::{engine::general_purpose::STANDARD as B64, Engine};
use hmac::{Hmac, Mac};
use sha1::Sha1;

use crate::{constant_time_eq, CallCommand, CallEvent, TelephonyError};

type HmacSha1 = Hmac<Sha1>;

/// TwiML that connects the call to our bidirectional media stream.
/// Caller/called numbers ride as customParameters (the stream URL
/// itself cannot carry a query string) and arrive in `start`.
pub fn twiml_stream(wss_url: &str, from: &str, to: &str) -> String {
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<Response><Connect><Stream url=\"{}\"><Parameter name=\"from\" value=\"{}\"/><Parameter name=\"to\" value=\"{}\"/></Stream></Connect></Response>",
        xml_escape(wss_url),
        xml_escape(from),
        xml_escape(to)
    )
}

/// Polite TwiML refusal used at zero budget (no paid pipeline).
pub fn twiml_refusal() -> String {
    "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<Response><Say>Thank you for calling. Our appointment assistant is not available right now. Please call again later.</Say></Response>".to_string()
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// Compute the X-Twilio-Signature for a webhook request.
pub fn sign(url: &str, params: &[(String, String)], auth_token: &str) -> String {
    let mut sorted: Vec<&(String, String)> = params.iter().collect();
    sorted.sort_by(|a, b| a.0.cmp(&b.0));
    let mut data = url.to_string();
    for (k, v) in sorted {
        data.push_str(k);
        data.push_str(v);
    }
    let mut mac =
        HmacSha1::new_from_slice(auth_token.as_bytes()).expect("HMAC accepts any key length");
    mac.update(data.as_bytes());
    B64.encode(mac.finalize().into_bytes())
}

/// Verify an X-Twilio-Signature header value (constant-time).
pub fn verify_signature(
    url: &str,
    params: &[(String, String)],
    signature: &str,
    auth_token: &str,
) -> Result<(), TelephonyError> {
    let expected = sign(url, params, auth_token);
    if constant_time_eq(expected.as_bytes(), signature.as_bytes()) {
        Ok(())
    } else {
        Err(TelephonyError::BadSignature)
    }
}

/// Parse one inbound Twilio WS message. `connected` returns None
/// (protocol preamble); the following `start` begins the call.
/// Returns (event, stream_sid) — stream_sid is set on `start` and
/// echoed back on every outbound message.
pub fn parse_event(json: &str) -> Result<(Option<CallEvent>, Option<String>), TelephonyError> {
    let v: serde_json::Value =
        serde_json::from_str(json).map_err(|e| TelephonyError::Malformed(e.to_string()))?;
    let event = v["event"].as_str().unwrap_or_default();
    match event {
        "connected" => Ok((None, None)),
        "start" => {
            let stream_sid = v["start"]["streamSid"]
                .as_str()
                .unwrap_or_default()
                .to_string();
            let call_sid = v["start"]["callSid"]
                .as_str()
                .unwrap_or_default()
                .to_string();
            // Caller/called numbers are not in the start message; they
            // arrive as webhook POST params. The server passes them via
            // customParameters when it builds the TwiML.
            let from = v["start"]["customParameters"]["from"]
                .as_str()
                .unwrap_or_default()
                .to_string();
            let to = v["start"]["customParameters"]["to"]
                .as_str()
                .unwrap_or_default()
                .to_string();
            Ok((
                Some(CallEvent::Started {
                    call_id: call_sid,
                    from,
                    to,
                }),
                Some(stream_sid),
            ))
        }
        "media" => {
            let payload = v["media"]["payload"].as_str().unwrap_or_default();
            let bytes = B64
                .decode(payload)
                .map_err(|e| TelephonyError::Malformed(e.to_string()))?;
            let pcm8 = va_audio::mulaw_decode_frame(&bytes);
            Ok((
                Some(CallEvent::Media {
                    pcm16: va_audio::resample_8k_to_16k(&pcm8),
                }),
                None,
            ))
        }
        "dtmf" => {
            let digit = v["dtmf"]["digit"].as_str().unwrap_or_default();
            match digit.chars().next() {
                Some(c) => Ok((Some(CallEvent::Dtmf(c)), None)),
                None => Err(TelephonyError::Malformed("dtmf without digit".into())),
            }
        }
        "mark" => Ok((
            Some(CallEvent::PlaybackDone {
                marker: v["mark"]["name"].as_str().unwrap_or_default().to_string(),
            }),
            None,
        )),
        "stop" => Ok((
            Some(CallEvent::Stopped {
                reason: "twilio stop".into(),
            }),
            None,
        )),
        other => Err(TelephonyError::Malformed(format!("unknown event {other}"))),
    }
}

/// Encode one outbound command for the Twilio WS. SendDtmf is not
/// supported by Twilio Media Streams and returns an error.
pub fn encode_command(cmd: &CallCommand, stream_sid: &str) -> Result<String, TelephonyError> {
    match cmd {
        CallCommand::PlayAudio { pcm16 } => {
            let pcm8 = va_audio::resample_16k_to_8k(pcm16);
            let mulaw = va_audio::mulaw_encode_frame(&pcm8);
            Ok(serde_json::json!({
                "event": "media",
                "streamSid": stream_sid,
                "media": { "payload": B64.encode(mulaw) },
            })
            .to_string())
        }
        CallCommand::ClearAudio => Ok(serde_json::json!({
            "event": "clear",
            "streamSid": stream_sid,
        })
        .to_string()),
        CallCommand::Checkpoint { marker } => Ok(serde_json::json!({
            "event": "mark",
            "streamSid": stream_sid,
            "mark": { "name": marker },
        })
        .to_string()),
        CallCommand::SendDtmf(_) => Err(TelephonyError::Malformed(
            "twilio media streams does not support outbound dtmf".into(),
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn twiml_connects_bidirectional_stream() {
        let xml = twiml_stream(
            "wss://example.test/ws/twilio",
            "+919876543210",
            "+15551234567",
        );
        assert!(xml.contains("<Connect><Stream url=\"wss://example.test/ws/twilio\">"));
    }

    #[test]
    fn signature_round_trip_and_tamper_rejected() {
        let params = vec![
            ("To".to_string(), "+15551234567".to_string()),
            ("From".to_string(), "+919876543210".to_string()),
            ("CallSid".to_string(), "CA123".to_string()),
        ];
        let sig = sign(
            "https://example.test/webhooks/twilio/voice",
            &params,
            "token",
        );
        // Param order must not matter (sorted before signing).
        let mut shuffled = params.clone();
        shuffled.reverse();
        assert!(verify_signature(
            "https://example.test/webhooks/twilio/voice",
            &shuffled,
            &sig,
            "token"
        )
        .is_ok());
        assert!(verify_signature(
            "https://example.test/webhooks/twilio/voice",
            &params,
            &sig,
            "wrong-token"
        )
        .is_err());
        assert!(verify_signature(
            "https://example.test/webhooks/twilio/other",
            &params,
            &sig,
            "token"
        )
        .is_err());
    }

    #[test]
    fn parse_connected_start_media_dtmf_mark_stop() {
        let (ev, sid) =
            parse_event(r#"{"event":"connected","protocol":"Call","version":"1.0.0"}"#).unwrap();
        assert!(ev.is_none() && sid.is_none());

        let (ev, sid) = parse_event(
            r#"{"event":"start","sequenceNumber":"1","start":{"streamSid":"MZ123","callSid":"CA123","accountSid":"AC123","tracks":["inbound"],"customParameters":{"from":"+919876543210","to":"+15551234567"},"mediaFormat":{"encoding":"audio/x-mulaw","sampleRate":8000,"channels":1}}}"#,
        )
        .unwrap();
        assert_eq!(sid.as_deref(), Some("MZ123"));
        match ev {
            Some(CallEvent::Started { call_id, from, to }) => {
                assert_eq!(call_id, "CA123");
                assert_eq!(from, "+919876543210");
                assert_eq!(to, "+15551234567");
            }
            other => panic!("expected Started, got {other:?}"),
        }

        let payload = B64.encode([0xFFu8; 160]);
        let (ev, _) = parse_event(&format!(
            r#"{{"event":"media","streamSid":"MZ123","media":{{"track":"inbound","chunk":"2","timestamp":"20","payload":"{payload}"}}}}"#
        ))
        .unwrap();
        match ev {
            Some(CallEvent::Media { pcm16 }) => assert_eq!(pcm16.len(), 320),
            other => panic!("expected Media, got {other:?}"),
        }

        let (ev, _) =
            parse_event(r#"{"event":"dtmf","streamSid":"MZ123","dtmf":{"digit":"5"}}"#).unwrap();
        assert_eq!(ev, Some(CallEvent::Dtmf('5')));

        let (ev, _) =
            parse_event(r#"{"event":"mark","streamSid":"MZ123","mark":{"name":"greeting-done"}}"#)
                .unwrap();
        assert_eq!(
            ev,
            Some(CallEvent::PlaybackDone {
                marker: "greeting-done".into()
            })
        );

        let (ev, _) =
            parse_event(r#"{"event":"stop","streamSid":"MZ123","stop":{"callSid":"CA123"}}"#)
                .unwrap();
        assert!(matches!(ev, Some(CallEvent::Stopped { .. })));
    }

    #[test]
    fn encode_media_mark_clear_and_dtmf_unsupported() {
        let wire = encode_command(
            &CallCommand::PlayAudio {
                pcm16: vec![0; 320],
            },
            "MZ123",
        )
        .unwrap();
        let v: serde_json::Value = serde_json::from_str(&wire).unwrap();
        assert_eq!(v["event"], "media");
        assert_eq!(v["streamSid"], "MZ123");
        assert_eq!(
            B64.decode(v["media"]["payload"].as_str().unwrap())
                .unwrap()
                .len(),
            160
        );

        let wire = encode_command(&CallCommand::ClearAudio, "MZ123").unwrap();
        assert!(wire.contains("\"clear\""));

        let wire = encode_command(
            &CallCommand::Checkpoint {
                marker: "m1".into(),
            },
            "MZ123",
        )
        .unwrap();
        assert!(wire.contains("\"mark\"") && wire.contains("m1"));

        assert!(encode_command(&CallCommand::SendDtmf("5".into()), "MZ123").is_err());
    }
}
