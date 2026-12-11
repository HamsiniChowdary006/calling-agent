//! Exotel Voicebot / AgentStream adapter.
//!
//! Wire facts (Exotel docs): JSON WebSocket messages both ways;
//! `connected`, `start`, `media`, `dtmf`, `mark`, `stop` inbound;
//! `media`, `mark`, `clear` outbound. Audio is 16-bit linear PCM mono
//! little-endian, base64 in the payload (8kHz default, 16/24kHz by
//! query param). Outbound chunks must be multiples of 320 bytes
//! (3.2KB–100KB). Authentication is HTTP Basic
//! `base64(API_KEY:API_TOKEN)` or IP whitelisting.

use crate::{constant_time_eq, CallCommand, CallEvent, TelephonyError};
use base64::{engine::general_purpose::STANDARD as B64, Engine};

/// Bot-endpoint reply naming this call's WebSocket URL. Per Exotel
/// guidance the per-call token rides in the URL path, never the query.
pub fn bot_endpoint_reply(wss_url: &str) -> String {
    serde_json::json!({ "url": wss_url }).to_string()
}

/// Verify `Authorization: Basic base64(api_key:api_token)`.
pub fn verify_basic_auth(
    authorization_header: &str,
    api_key: &str,
    api_token: &str,
) -> Result<(), TelephonyError> {
    let encoded = authorization_header
        .strip_prefix("Basic ")
        .ok_or(TelephonyError::BadAuth)?;
    let decoded = B64
        .decode(encoded.trim())
        .map_err(|_| TelephonyError::BadAuth)?;
    let expected = format!("{api_key}:{api_token}");
    if constant_time_eq(&decoded, expected.as_bytes()) {
        Ok(())
    } else {
        Err(TelephonyError::BadAuth)
    }
}

fn pcm16le_to_samples(bytes: &[u8]) -> Vec<i16> {
    bytes
        .chunks_exact(2)
        .map(|b| i16::from_le_bytes([b[0], b[1]]))
        .collect()
}

fn samples_to_pcm16le(samples: &[i16]) -> Vec<u8> {
    samples.iter().flat_map(|s| s.to_le_bytes()).collect()
}

fn get_str<'a>(v: &'a serde_json::Value, path: &[&str]) -> Option<&'a str> {
    let mut cur = v;
    for key in path {
        cur = cur.get(key)?;
    }
    cur.as_str()
}

/// Parse one inbound Exotel WebSocket JSON message. `sample_rate` is
/// the negotiated rate from the start event (8000 default).
pub fn parse_event(json: &str, sample_rate: u32) -> Result<Option<CallEvent>, TelephonyError> {
    let v: serde_json::Value =
        serde_json::from_str(json).map_err(|e| TelephonyError::Malformed(e.to_string()))?;
    match get_str(&v, &["event"]) {
        Some("connected") => Ok(None), // wait for start
        Some("start") => Ok(Some(CallEvent::Started {
            call_id: get_str(&v, &["start", "call_sid"])
                .or_else(|| get_str(&v, &["stream_sid"]))
                .unwrap_or_default()
                .to_string(),
            from: get_str(&v, &["start", "from"])
                .unwrap_or_default()
                .to_string(),
            to: get_str(&v, &["start", "to"])
                .unwrap_or_default()
                .to_string(),
        })),
        Some("media") => {
            let payload = get_str(&v, &["media", "payload"])
                .ok_or_else(|| TelephonyError::Malformed("media without payload".into()))?;
            let bytes = B64
                .decode(payload)
                .map_err(|e| TelephonyError::Malformed(e.to_string()))?;
            let samples = pcm16le_to_samples(&bytes);
            let pcm16 = if sample_rate == 8000 {
                va_audio::resample_8k_to_16k(&samples)
            } else {
                samples
            };
            Ok(Some(CallEvent::Media { pcm16 }))
        }
        Some("dtmf") => {
            let digit = get_str(&v, &["dtmf", "digit"])
                .and_then(|s| s.chars().next())
                .ok_or_else(|| TelephonyError::Malformed("dtmf without digit".into()))?;
            Ok(Some(CallEvent::Dtmf(digit)))
        }
        Some("mark") => Ok(Some(CallEvent::PlaybackDone {
            marker: get_str(&v, &["mark", "name"])
                .unwrap_or_default()
                .to_string(),
        })),
        Some("stop") => Ok(Some(CallEvent::Stopped {
            reason: get_str(&v, &["stop", "reason"])
                .unwrap_or("stopped")
                .to_string(),
        })),
        other => Err(TelephonyError::Malformed(format!(
            "unknown exotel event: {other:?}"
        ))),
    }
}

/// Encode one outbound command. Exotel requires outbound audio chunks
/// to be multiples of 320 bytes; 16kHz bot audio is downsampled to
/// 8kHz PCM and padded to the next 320-byte boundary with silence.
pub fn encode_command(cmd: &CallCommand, stream_sid: &str) -> Result<String, TelephonyError> {
    match cmd {
        CallCommand::PlayAudio { pcm16 } => {
            let pcm8 = va_audio::resample_16k_to_8k(pcm16);
            let mut bytes = samples_to_pcm16le(&pcm8);
            if bytes.len() % 320 != 0 {
                let pad = 320 - (bytes.len() % 320);
                bytes.resize(bytes.len() + pad, 0);
            }
            if bytes.is_empty() || bytes.len() % 320 != 0 {
                return Err(TelephonyError::BadChunkSize(bytes.len()));
            }
            Ok(serde_json::json!({
                "event": "media",
                "stream_sid": stream_sid,
                "media": { "payload": B64.encode(bytes) }
            })
            .to_string())
        }
        CallCommand::ClearAudio => Ok(serde_json::json!({
            "event": "clear",
            "stream_sid": stream_sid
        })
        .to_string()),
        CallCommand::Checkpoint { marker } => Ok(serde_json::json!({
            "event": "mark",
            "stream_sid": stream_sid,
            "mark": { "name": marker }
        })
        .to_string()),
        CallCommand::SendDtmf(_) => Err(TelephonyError::Malformed(
            "Exotel AgentStream does not support outbound DTMF".into(),
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn basic_auth_verifies_and_rejects() {
        let header = format!("Basic {}", B64.encode("mykey:mytoken"));
        assert!(verify_basic_auth(&header, "mykey", "mytoken").is_ok());
        assert_eq!(
            verify_basic_auth(&header, "mykey", "wrong"),
            Err(TelephonyError::BadAuth)
        );
        assert_eq!(
            verify_basic_auth("Bearer xyz", "mykey", "mytoken"),
            Err(TelephonyError::BadAuth)
        );
    }

    #[test]
    fn media_event_decodes_pcm16le_and_upsamples() {
        let samples = vec![6000i16; 160];
        let payload = B64.encode(samples_to_pcm16le(&samples));
        let json = format!(r#"{{"event":"media","media":{{"payload":"{payload}"}}}}"#);
        match parse_event(&json, 8000).unwrap() {
            Some(CallEvent::Media { pcm16 }) => {
                assert_eq!(pcm16.len(), 320);
                assert_eq!(pcm16[0], 6000);
            }
            other => panic!("expected media, got {other:?}"),
        }
        assert_eq!(parse_event(r#"{"event":"connected"}"#, 8000).unwrap(), None);
    }

    #[test]
    fn outbound_audio_is_padded_to_320_byte_multiple() {
        let cmd = CallCommand::PlayAudio {
            pcm16: vec![1000i16; 100], // 50 samples @8k = 100 bytes -> padded to 320
        };
        let wire = encode_command(&cmd, "stream-1").unwrap();
        let v: serde_json::Value = serde_json::from_str(&wire).unwrap();
        let bytes = B64.decode(v["media"]["payload"].as_str().unwrap()).unwrap();
        assert_eq!(bytes.len() % 320, 0);
        assert!(encode_command(&CallCommand::ClearAudio, "s")
            .unwrap()
            .contains("clear"));
        assert!(encode_command(&CallCommand::SendDtmf("5".into()), "s").is_err());
    }

    #[test]
    fn start_and_stop_parse() {
        let start = parse_event(
            r#"{"event":"start","stream_sid":"st-1","start":{"call_sid":"call-9","from":"+919876543210","to":"+918047123456"}}"#,
            8000,
        )
        .unwrap();
        assert!(matches!(start, Some(CallEvent::Started { .. })));
        let stop = parse_event(r#"{"event":"stop","stop":{"reason":"callended"}}"#, 8000).unwrap();
        assert!(matches!(stop, Some(CallEvent::Stopped { .. })));
    }
}
