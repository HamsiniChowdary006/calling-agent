//! Core domain for the inbound voice agent.
//!
//! Pure, provider-agnostic logic: call state machine, barge-in epochs,
//! language handling, generic inbound intents/slots, and compliance helpers.
//! Telephony, STT, TTS and LLM providers live behind traits in later crates
//! so the same dialog core runs on Plivo, Exotel, a fake PSTN driver, or a
//! browser-mic simulator.

pub mod config;

use serde::{Deserialize, Serialize};

/// Languages supported in Phase 1 (the 11-language TTS set).
/// STT may auto-detect a wider set; unsupported detections fall back here.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Language {
    EnIn,
    HiIn,
    TeIn,
    TaIn,
    KnIn,
    MlIn,
    MrIn,
    BnIn,
    GuIn,
    PaIn,
    OdIn,
}

impl Language {
    pub fn all() -> [Language; 11] {
        [
            Language::EnIn,
            Language::HiIn,
            Language::TeIn,
            Language::TaIn,
            Language::KnIn,
            Language::MlIn,
            Language::MrIn,
            Language::BnIn,
            Language::GuIn,
            Language::PaIn,
            Language::OdIn,
        ]
    }

    pub fn bcp47(self) -> &'static str {
        match self {
            Language::EnIn => "en-IN",
            Language::HiIn => "hi-IN",
            Language::TeIn => "te-IN",
            Language::TaIn => "ta-IN",
            Language::KnIn => "kn-IN",
            Language::MlIn => "ml-IN",
            Language::MrIn => "mr-IN",
            Language::BnIn => "bn-IN",
            Language::GuIn => "gu-IN",
            Language::PaIn => "pa-IN",
            Language::OdIn => "od-IN",
        }
    }

    /// Map an STT-detected BCP-47 code to a supported language.
    /// Unknown/unsupported codes fall back to Indian English rather than
    /// failing the call — the dialog layer then offers a language choice.
    pub fn from_detected(code: &str) -> Language {
        match code {
            "hi-IN" | "hi" => Language::HiIn,
            "te-IN" | "te" => Language::TeIn,
            "ta-IN" | "ta" => Language::TaIn,
            "kn-IN" | "kn" => Language::KnIn,
            "ml-IN" | "ml" => Language::MlIn,
            "mr-IN" | "mr" => Language::MrIn,
            "bn-IN" | "bn" => Language::BnIn,
            "gu-IN" | "gu" => Language::GuIn,
            "pa-IN" | "pa" => Language::PaIn,
            "od-IN" | "or-IN" | "od" | "or" => Language::OdIn,
            _ => Language::EnIn,
        }
    }

    pub fn greeting(self) -> &'static str {
        // Greetings disclose AI identity up front (TRAI/DPDP good practice
        // and caller trust). Keep them short: first audio must be fast.
        match self {
            Language::EnIn => "Hello, you are speaking with an AI assistant. How can I help you?",
            Language::HiIn => "Namaste, aap ek AI sahayak se baat kar rahe hain. Main aapki kaise madad kar sakta hoon?",
            Language::TeIn => "Namaskaram, meeru AI sahayakuditho matladutunnaru. Nenu meeku ela sahayam cheyagalanu?",
            Language::TaIn => "Vanakkam, neengal oru AI udhaviyudane pesugireergal. Naan ungalukku eppadi udhava mudiyum?",
            Language::KnIn => "Namaskara, neevu AI sahayakara jote matanaduttiddiri. Naanu nimage hege sahaya madabahudu?",
            Language::MlIn => "Namaskaram, ningal oru AI sahayiyodu samsarikkukayanu. Enikku ningale engane sahayikkan kazhiyum?",
            Language::MrIn => "Namaskar, tumhi AI sahayyakashi bolat aahat. Mi tumhala kashi madat karu shakto?",
            Language::BnIn => "Nomoskar, apni ekjon AI sahayoker shathe kotha bolchhen. Ami apnake kibhabe shahajjo korte pari?",
            Language::GuIn => "Namaste, tame ek AI sahayak sathe vaat karo chho. Hu tamari kevi rite madad kari shaku?",
            Language::PaIn => "Sat Sri Akal, tusi ik AI sahayak naal gal kar rahe ho. Main tuhadi kive madad kar sakda haan?",
            Language::OdIn => "Namaskar, apana jane AI sahayakanka sahita katha houchhanti. Mu apananku kemiti sahajya kari paribi?",
        }
    }
}

/// Call lifecycle. Illegal transitions are rejected, never silently coerced.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum CallState {
    Ringing,
    Greeting,
    Listening,
    Thinking,
    Speaking,
    Transferring,
    Ended,
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum CoreError {
    #[error("illegal call transition from {from:?} to {to:?}")]
    IllegalTransition { from: CallState, to: CallState },
    #[error("call has ended")]
    CallEnded,
}

/// Generic inbound intents. Domain deployments extend this set (or map
/// intents to tools) without touching the call state machine.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Intent {
    Faq,
    BookAppointment,
    CheckStatus,
    MakePaymentEnquiry,
    Complaint,
    HumanHandoff,
    Unknown,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Slots {
    pub name: Option<String>,
    pub phone_last4: Option<String>,
    pub reference_id: Option<String>,
    pub date: Option<String>,
    pub time: Option<String>,
}

impl Slots {
    /// Which slots a booking flow still needs, in asking order.
    pub fn missing_for_booking(&self) -> Vec<&'static str> {
        let mut missing = Vec::new();
        if self.name.is_none() {
            missing.push("name");
        }
        if self.date.is_none() {
            missing.push("date");
        }
        if self.time.is_none() {
            missing.push("time");
        }
        missing
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CallSession {
    pub call_id: String,
    pub state: CallState,
    pub language: Language,
    /// Monotonic turn counter. Every bot utterance is tagged with the epoch
    /// it was generated for; barge-in increments the epoch so stale TTS
    /// audio can be dropped instead of talking over the caller.
    pub epoch: u64,
    pub intent: Intent,
    pub slots: Slots,
    /// Recording is off unless the caller was told and consent handling in
    /// the deployment permits it. Default: no recording.
    pub recording_consented: bool,
    pub turn_count: u32,
}

impl CallSession {
    pub fn new(call_id: impl Into<String>, language: Language) -> Self {
        Self {
            call_id: call_id.into(),
            state: CallState::Ringing,
            language,
            epoch: 0,
            intent: Intent::Unknown,
            slots: Slots::default(),
            recording_consented: false,
            turn_count: 0,
        }
    }

    fn go(&mut self, to: CallState, allowed: &[CallState]) -> Result<(), CoreError> {
        if self.state == CallState::Ended {
            return Err(CoreError::CallEnded);
        }
        if !allowed.contains(&self.state) {
            return Err(CoreError::IllegalTransition {
                from: self.state,
                to,
            });
        }
        self.state = to;
        Ok(())
    }

    pub fn answer(&mut self) -> Result<(), CoreError> {
        self.go(CallState::Greeting, &[CallState::Ringing])
    }

    pub fn greeting_done(&mut self) -> Result<(), CoreError> {
        self.go(
            CallState::Listening,
            &[CallState::Greeting, CallState::Speaking],
        )
    }

    pub fn caller_finished_speaking(&mut self) -> Result<(), CoreError> {
        self.turn_count += 1;
        self.go(CallState::Thinking, &[CallState::Listening])
    }

    pub fn start_speaking(&mut self) -> Result<(), CoreError> {
        self.go(
            CallState::Speaking,
            &[CallState::Thinking, CallState::Greeting],
        )
    }

    /// Caller spoke over the bot. Increment the epoch (invalidating any
    /// in-flight TTS for the old epoch) and return to Listening.
    /// Returns the new epoch the next bot turn must use.
    pub fn barge_in(&mut self) -> Result<u64, CoreError> {
        self.go(
            CallState::Listening,
            &[CallState::Speaking, CallState::Thinking],
        )?;
        self.epoch += 1;
        Ok(self.epoch)
    }

    /// True if audio tagged with `epoch` may still be played.
    pub fn epoch_is_current(&self, epoch: u64) -> bool {
        epoch == self.epoch && self.state != CallState::Ended
    }

    pub fn transfer_to_human(&mut self) -> Result<(), CoreError> {
        self.intent = Intent::HumanHandoff;
        self.go(
            CallState::Transferring,
            &[
                CallState::Listening,
                CallState::Thinking,
                CallState::Speaking,
            ],
        )
    }

    pub fn end(&mut self) {
        self.state = CallState::Ended;
        self.epoch += 1;
    }
}

/// Mask a phone number for logs/transcripts: keep country code and last 2.
pub fn mask_phone(number: &str) -> String {
    let digits: String = number.chars().filter(|c| c.is_ascii_digit()).collect();
    if digits.len() <= 4 {
        return "***".to_string();
    }
    let last2 = &digits[digits.len() - 2..];
    format!("+***{last2}")
}

/// Redact long digit runs (OTP/account-like) from a transcript line.
pub fn redact_digit_runs(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut run = String::new();
    let flush = |run: &mut String, out: &mut String| {
        if run.len() >= 6 {
            out.push_str("[redacted]");
        } else {
            out.push_str(run);
        }
        run.clear();
    };
    for ch in text.chars() {
        if ch.is_ascii_digit() {
            run.push(ch);
        } else {
            flush(&mut run, &mut out);
            out.push(ch);
        }
    }
    flush(&mut run, &mut out);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn happy_path_call_flow() {
        let mut s = CallSession::new("call-1", Language::HiIn);
        s.answer().unwrap();
        s.greeting_done().unwrap();
        s.caller_finished_speaking().unwrap();
        s.start_speaking().unwrap();
        s.greeting_done().unwrap(); // speaking -> listening
        assert_eq!(s.turn_count, 1);
    }

    #[test]
    fn illegal_transition_is_rejected() {
        let mut s = CallSession::new("call-2", Language::EnIn);
        assert!(s.start_speaking().is_err());
    }

    #[test]
    fn barge_in_invalidates_stale_tts_epoch() {
        let mut s = CallSession::new("call-3", Language::TeIn);
        s.answer().unwrap();
        s.greeting_done().unwrap();
        s.caller_finished_speaking().unwrap();
        s.start_speaking().unwrap();
        let spoken_epoch = s.epoch;
        let new_epoch = s.barge_in().unwrap();
        assert_eq!(new_epoch, spoken_epoch + 1);
        assert!(!s.epoch_is_current(spoken_epoch));
        assert!(s.epoch_is_current(new_epoch));
        assert_eq!(s.state, CallState::Listening);
    }

    #[test]
    fn ended_call_rejects_further_transitions() {
        let mut s = CallSession::new("call-4", Language::EnIn);
        s.end();
        assert_eq!(s.answer(), Err(CoreError::CallEnded));
        assert!(!s.epoch_is_current(s.epoch));
    }

    #[test]
    fn language_detection_falls_back_safely() {
        assert_eq!(Language::from_detected("te-IN"), Language::TeIn);
        assert_eq!(Language::from_detected("or-IN"), Language::OdIn);
        assert_eq!(Language::from_detected("xx-YY"), Language::EnIn);
        assert_eq!(Language::HiIn.bcp47(), "hi-IN");
    }

    #[test]
    fn booking_slots_report_missing_in_order() {
        let mut slots = Slots::default();
        assert_eq!(slots.missing_for_booking(), vec!["name", "date", "time"]);
        slots.name = Some("Asha".into());
        slots.date = Some("2026-12-15".into());
        slots.time = Some("10:30".into());
        assert!(slots.missing_for_booking().is_empty());
    }

    #[test]
    fn pii_helpers_mask_and_redact() {
        assert_eq!(mask_phone("+91 98765 43210"), "+***10");
        assert_eq!(mask_phone("123"), "***");
        assert_eq!(
            redact_digit_runs("my otp is 482910 and ref 42"),
            "my otp is [redacted] and ref 42"
        );
    }

    #[test]
    fn recording_defaults_to_no_consent() {
        let s = CallSession::new("call-5", Language::EnIn);
        assert!(!s.recording_consented);
        assert!(Language::EnIn.greeting().contains("AI assistant"));
    }

    #[test]
    fn human_handoff_sets_intent() {
        let mut s = CallSession::new("call-6", Language::KnIn);
        s.answer().unwrap();
        s.greeting_done().unwrap();
        s.transfer_to_human().unwrap();
        assert_eq!(s.intent, Intent::HumanHandoff);
        assert_eq!(s.state, CallState::Transferring);
    }
}

/// Hard spend guard for zero-budget operation.
///
/// All money is integer paise (₹1 = 100 paise) to avoid float drift.
/// Defaults are zero: paid providers stay disabled until the owner sets
/// an explicit cap. A call that would breach the cap is refused before
/// any paid API is touched, and in-flight calls are cut at the per-call
/// cap by the dialog layer checking `can_spend` before each paid step.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BudgetGuard {
    /// Total allowed spend for the period (e.g. month). 0 = no paid calls.
    pub period_cap_paise: u64,
    /// Spend already recorded this period.
    pub spent_paise: u64,
    /// Maximum spend for a single call. 0 = no paid calls.
    pub per_call_cap_paise: u64,
    /// Maximum billable minutes for a single call (telephony pulse guard).
    pub per_call_max_minutes: u32,
}

impl Default for BudgetGuard {
    fn default() -> Self {
        Self {
            period_cap_paise: 0,
            spent_paise: 0,
            per_call_cap_paise: 0,
            per_call_max_minutes: 5,
        }
    }
}

impl BudgetGuard {
    /// Remaining period budget in paise.
    pub fn remaining_paise(&self) -> u64 {
        self.period_cap_paise.saturating_sub(self.spent_paise)
    }

    /// May a paid step costing `estimated_paise` proceed on a call that
    /// has already spent `call_spent_paise` and lasted `call_minutes`?
    pub fn can_spend(
        &self,
        estimated_paise: u64,
        call_spent_paise: u64,
        call_minutes: u32,
    ) -> bool {
        if self.period_cap_paise == 0 || self.per_call_cap_paise == 0 {
            return false;
        }
        if call_minutes >= self.per_call_max_minutes {
            return false;
        }
        estimated_paise <= self.remaining_paise()
            && call_spent_paise.saturating_add(estimated_paise) <= self.per_call_cap_paise
    }

    /// Record actual spend after a paid step completes.
    pub fn record(&mut self, actual_paise: u64) {
        self.spent_paise = self.spent_paise.saturating_add(actual_paise);
    }

    /// Caps from environment (trial setup). Unset/invalid = ₹0 caps:
    /// paid providers stay refused until caps are set deliberately.
    /// BUDGET_PERIOD_CAP_PAISE, BUDGET_PER_CALL_CAP_PAISE,
    /// BUDGET_PER_CALL_MAX_MINUTES.
    pub fn from_env() -> Self {
        Self::from_lookup(|k| std::env::var(k).ok())
    }

    pub fn from_lookup<F: Fn(&str) -> Option<String>>(get: F) -> Self {
        let parse_u64 = |k: &str| {
            get(k)
                .and_then(|v| v.trim().parse::<u64>().ok())
                .unwrap_or(0)
        };
        Self {
            period_cap_paise: parse_u64("BUDGET_PERIOD_CAP_PAISE"),
            spent_paise: 0,
            per_call_cap_paise: parse_u64("BUDGET_PER_CALL_CAP_PAISE"),
            per_call_max_minutes: get("BUDGET_PER_CALL_MAX_MINUTES")
                .and_then(|v| v.trim().parse::<u32>().ok())
                .unwrap_or(5),
        }
    }

    /// Estimated cost of one inbound call in paise.
    /// `telephony_paise_per_min`, `stt_paise_per_min` are per-minute rates;
    /// `tts_paise_per_1000_chars` is the TTS rate; LLM is a flat estimate.
    /// Telephony minutes round up to the provider pulse (30s for Plivo India).
    pub fn estimate_call_paise(
        minutes: f64,
        telephony_paise_per_min: u64,
        stt_paise_per_min: u64,
        tts_chars: u64,
        tts_paise_per_1000_chars: u64,
        llm_paise: u64,
    ) -> u64 {
        let billed_minutes = (minutes * 2.0).ceil() / 2.0; // 30-second pulse
        let telephony = (billed_minutes * telephony_paise_per_min as f64).ceil() as u64;
        let stt = (minutes * stt_paise_per_min as f64).ceil() as u64;
        let tts = tts_chars
            .saturating_mul(tts_paise_per_1000_chars)
            .div_ceil(1000);
        telephony + stt + tts + llm_paise
    }
}

#[cfg(test)]
mod budget_tests {
    use super::*;

    #[test]
    fn budget_guard_from_env_lookup() {
        let g = BudgetGuard::from_lookup(|_| None);
        assert_eq!(g.period_cap_paise, 0);
        assert!(!g.can_spend(1, 0, 0));
        let mut g = BudgetGuard::from_lookup(|k| match k {
            "BUDGET_PERIOD_CAP_PAISE" => Some("100000".into()),
            "BUDGET_PER_CALL_CAP_PAISE" => Some("600".into()),
            "BUDGET_PER_CALL_MAX_MINUTES" => Some("5".into()),
            _ => None,
        });
        assert_eq!(g.period_cap_paise, 100000);
        assert!(g.can_spend(491, 0, 0));
        g.record(99_800);
        assert!(!g.can_spend(491, 0, 0));
        let g = BudgetGuard::from_lookup(|_| Some("not-a-number".into()));
        assert_eq!(g.period_cap_paise, 0);
    }

    #[test]
    fn zero_budget_blocks_all_paid_steps() {
        let g = BudgetGuard::default();
        assert!(!g.can_spend(1, 0, 0));
        assert_eq!(g.remaining_paise(), 0);
    }

    #[test]
    fn caps_are_enforced_per_call_and_per_period() {
        let mut g = BudgetGuard {
            period_cap_paise: 10_000, // ₹100
            spent_paise: 0,
            per_call_cap_paise: 500, // ₹5 per call
            per_call_max_minutes: 5,
        };
        assert!(g.can_spend(400, 0, 1));
        assert!(!g.can_spend(600, 0, 1)); // per-call cap
        assert!(!g.can_spend(100, 450, 1)); // call already near cap
        assert!(!g.can_spend(100, 0, 5)); // minute cap
        g.record(9_950);
        assert!(!g.can_spend(100, 0, 1)); // period cap nearly exhausted
        assert!(g.can_spend(50, 0, 1));
    }

    #[test]
    fn estimate_matches_published_india_rates() {
        // 3-min call: Plivo ₹0.38/min (38p), Sarvam STT ₹0.49/min (49p),
        // Bulbul v4 Flash ₹2.00/1000 chars (200p), ~1000 bot chars, LLM ~30p.
        let est = BudgetGuard::estimate_call_paise(3.0, 38, 49, 1000, 200, 30);
        assert_eq!(est, 114 + 147 + 200 + 30);
        // 40-second call bills as 60 seconds of telephony (30s pulse).
        let short = BudgetGuard::estimate_call_paise(40.0 / 60.0, 38, 49, 0, 200, 0);
        assert_eq!(short, 38 + 33);
    }
}
