//! Telephony adapters + fake PSTN driver (PR4).
//!
//! One provider-agnostic event model, two real adapters:
//! - **Plivo** (primary for India): Answer-URL XML `<Stream>`, JSON
//!   WebSocket events (start/media/dtmf/stop), `playAudio`/`clearAudio`
//!   out, V3 HMAC-SHA256 signature validation.
//! - **Exotel** (secondary): Voicebot/AgentStream JSON events
//!   (connected/start/media/dtmf/mark/stop), PCM16 audio, `clear` for
//!   barge-in, Basic-auth verification.
//! - **Twilio** (college/trial path): Media Streams over US trial
//!   numbers — no business KYC, unlike Indian DIDs. TwiML
//!   `<Connect><Stream>`, μ-law media, `clear` barge-in, HMAC-SHA1
//!   webhook signatures.
//!
//! All provider audio is normalized to 16kHz PCM frames at this
//! boundary, so the dialog pipeline never sees wire formats. The
//! [`fake`] driver speaks the same event model, letting full clinic
//! calls run in CI with no carrier, no keys, and no spend. Paid
//! providers are admitted only through the `BudgetGuard` (zero
//! budget = fake only) and every call leaves a CDR with masked numbers.

pub mod cdr;
pub mod exotel;
pub mod fake;
pub mod plivo;
pub mod twilio;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Provider {
    Plivo,
    Exotel,
    Twilio,
    Fake,
}

impl Provider {
    /// Fake calls cost nothing; real providers bill per minute.
    pub fn is_paid(self) -> bool {
        self != Provider::Fake
    }
    pub fn name(self) -> &'static str {
        match self {
            Provider::Plivo => "plivo",
            Provider::Exotel => "exotel",
            Provider::Twilio => "twilio",
            Provider::Fake => "fake",
        }
    }
}

/// Events from the carrier, normalized.
#[derive(Debug, Clone, PartialEq)]
pub enum CallEvent {
    Started {
        call_id: String,
        from: String,
        to: String,
    },
    /// Caller audio, normalized to 16kHz mono PCM.
    Media {
        pcm16: Vec<i16>,
    },
    Dtmf(char),
    /// Bot audio up to a checkpoint/mark finished playing.
    PlaybackDone {
        marker: String,
    },
    /// Carrier confirmed the playback buffer was cleared (barge-in ack).
    Cleared,
    Stopped {
        reason: String,
    },
}

/// Commands to the carrier, normalized.
#[derive(Debug, Clone, PartialEq)]
pub enum CallCommand {
    /// Bot audio to play, 16kHz mono PCM (adapter converts to wire format).
    PlayAudio {
        pcm16: Vec<i16>,
    },
    /// Flush unplayed bot audio immediately (barge-in).
    ClearAudio,
    /// Ask the carrier to signal when audio before this marker finished.
    Checkpoint {
        marker: String,
    },
    SendDtmf(String),
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum TelephonyError {
    #[error("malformed provider message: {0}")]
    Malformed(String),
    #[error("signature verification failed")]
    BadSignature,
    #[error("authentication failed")]
    BadAuth,
    #[error("audio chunk size {0} is not a multiple of 320 bytes (Exotel requirement)")]
    BadChunkSize(usize),
    #[error("paid provider blocked by budget guard")]
    BudgetBlocked,
}

/// Constant-time byte comparison for signatures and credentials.
pub fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}
