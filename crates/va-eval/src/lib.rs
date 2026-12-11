//! Evaluation harness (PR7).
//!
//! - WER/CER computation for STT evaluation against public datasets.
//! - Dataset manifest validation: every dataset must declare a
//!   license; commercial use is allowed only for allowlisted
//!   licenses. Unverified entries are refused by the downloader —
//!   nothing about a dataset is assumed.
//! - Golden-call scenarios executed against the real dialog engine.

pub mod manifest;
pub mod scenarios;
pub mod wer;
