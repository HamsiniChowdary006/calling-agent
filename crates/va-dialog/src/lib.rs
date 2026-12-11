//! Speech + dialog layer (PR5).
//!
//! Provider traits keep the dialog engine independent of vendors:
//! - STT: local Indic sidecar (default at ₹0), Sarvam Saaras (paid,
//!   BudgetGuard-gated), fake (CI).
//! - TTS: local Indic Parler/Piper sidecar, Sarvam Bulbul (paid,
//!   gated), fake tones (CI).
//! - LLM: any OpenAI-compatible endpoint (local Ollama default),
//!   deterministic fake (CI).
//!
//! The engine enforces the clinic safety floor *before* the LLM sees
//! an utterance, executes clinic tools itself (the LLM only proposes
//! tool calls), filters LLM text through guardrails (no medical
//! advice, no invented fees), and streams replies clause-by-clause
//! into TTS with barge-in epochs from `va-core`.

pub mod engine;
pub mod langdetect;
pub mod normalize;
pub mod providers;
pub mod tools;

pub use engine::{DialogEngine, DialogTurn, TurnOutcome};
pub use providers::{
    FakeLlm, FakeStt, FakeTts, HttpLlm, LlmProvider, LlmReply, SarvamStt, SarvamTts, SidecarStt,
    SidecarTts, SttProvider, ToolCall, Transcript, TtsProvider,
};
