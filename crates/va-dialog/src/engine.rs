//! Dialog engine: safety floor → LLM → tools → guardrails → TTS.
//!
//! Order of operations per caller utterance:
//! 1. Deterministic safety classification (`va-clinic`). Emergency
//!    and clinical intents are answered by fixed scripts and the LLM
//!    is never called.
//! 2. Language detection (STT language cross-checked with script
//!    detection); the session language follows the caller.
//! 3. LLM proposes text + tool calls; tools execute deterministically.
//! 4. Guardrail filter on all bot text: medical-advice patterns and
//!    fee amounts are blocked and replaced with safe scripts.
//! 5. Reply is clause-segmented and synthesized; audio frames carry
//!    the session epoch so barge-in drops stale speech.

use crate::langdetect;
use crate::providers::{LlmProvider, ProviderError, TtsProvider};
use crate::tools::{system_prompt, tool_schemas, ToolExecutor, ToolResult};
use va_clinic::{classify, script, ClinicConfig, ClinicIntent};
use va_core::{CallSession, Language};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TurnOutcome {
    Continue,
    Booked { reference: String },
    TransferredToHuman,
    EmergencyEscalated,
}

#[derive(Debug, Clone)]
pub struct DialogTurn {
    /// Caller utterance as transcribed (for transcript storage).
    pub caller_text: String,
    pub reply_text: String,
    pub audio_frames: Vec<Vec<i16>>,
    pub epoch: u64,
    pub tool_results: Vec<ToolResult>,
    pub outcome: TurnOutcome,
    pub language: Language,
    /// True when the safety floor answered and the LLM was skipped.
    pub safety_floor: bool,
    /// True when guardrails replaced LLM text.
    pub guardrail_applied: bool,
}

pub struct DialogEngine {
    pub config: ClinicConfig,
    llm: Box<dyn LlmProvider>,
    tts: Box<dyn TtsProvider>,
    executor: ToolExecutor,
    history: Vec<(String, String)>,
    pub max_turns: u32,
}

const MEDICAL_PATTERNS: &[&str] = &[
    "you should take",
    "take paracetamol",
    "take this medicine",
    "mg ",
    "dosage",
    "diagnos",
    "you have ",
    "it sounds like",
    "prescri",
    "antibiotic",
    "treatment for",
];

/// Guardrail: block medical advice and invented fee amounts in bot
/// text. Returns (safe_text, applied).
pub fn guardrail_filter(text: &str, config: &ClinicConfig) -> (String, bool) {
    let lower = text.to_lowercase();
    if MEDICAL_PATTERNS.iter().any(|p| lower.contains(p)) {
        return (script(ClinicIntent::MedicalAdvice, config), true);
    }
    // Fee amounts: ₹ / rs / rupees followed by a number.
    let fee_amount = ["₹", "rs.", "rs ", "rupees"].iter().any(|marker| {
        lower
            .split(marker)
            .nth(1)
            .map(|rest| {
                rest.trim_start()
                    .chars()
                    .next()
                    .is_some_and(|c| c.is_ascii_digit())
            })
            .unwrap_or(false)
    });
    if fee_amount {
        return (script(ClinicIntent::Fees, config), true);
    }
    (text.to_string(), false)
}

impl DialogEngine {
    pub fn new(config: ClinicConfig, llm: Box<dyn LlmProvider>, tts: Box<dyn TtsProvider>) -> Self {
        Self {
            config,
            llm,
            tts,
            executor: ToolExecutor::new(),
            history: Vec::new(),
            max_turns: 20,
        }
    }

    pub fn with_schedule(
        config: ClinicConfig,
        llm: Box<dyn LlmProvider>,
        tts: Box<dyn TtsProvider>,
        schedule: va_clinic::Schedule,
    ) -> Self {
        let mut engine = Self::new(config, llm, tts);
        engine.executor = crate::tools::ToolExecutor::with_schedule(schedule);
        engine
    }

    pub fn with_shared_schedule(
        config: ClinicConfig,
        llm: Box<dyn LlmProvider>,
        tts: Box<dyn TtsProvider>,
        schedule: std::sync::Arc<std::sync::Mutex<va_clinic::Schedule>>,
    ) -> Self {
        let mut engine = Self::new(config, llm, tts);
        engine.executor = crate::tools::ToolExecutor::with_shared_schedule(schedule);
        engine
    }

    pub fn bookings(&self) -> Vec<va_clinic::Booking> {
        self.executor
            .schedule
            .lock()
            .map(|s| s.bookings())
            .unwrap_or_default()
    }

    pub fn greeting(&self, language: Language) -> String {
        va_clinic::greeting(language, &self.config)
    }

    fn synthesize(&self, text: &str, language: Language) -> Vec<Vec<i16>> {
        let mut segmenter = va_audio::ClauseSegmenter::new(12);
        let mut clauses = segmenter.push(text);
        if let Some(rest) = segmenter.finish() {
            clauses.push(rest);
        }
        let mut frames = Vec::new();
        for clause in clauses {
            if let Ok(mut f) = self.tts.synthesize(&clause, language) {
                frames.append(&mut f);
            }
        }
        frames
    }

    /// Handle one caller utterance (already transcribed).
    pub fn handle_utterance(
        &mut self,
        session: &mut CallSession,
        transcript: &str,
        stt_language: Option<Language>,
    ) -> Result<DialogTurn, ProviderError> {
        // 1. Safety floor — LLM never sees these.
        let intent = classify(transcript);
        let safety_outcome = match intent {
            ClinicIntent::Emergency => Some(TurnOutcome::EmergencyEscalated),
            ClinicIntent::MedicalAdvice
            | ClinicIntent::ReportsEnquiry
            | ClinicIntent::PrescriptionEnquiry
            | ClinicIntent::HumanHandoff => Some(TurnOutcome::TransferredToHuman),
            _ => None,
        };
        if let Some(outcome) = safety_outcome {
            let reply = script(intent, &self.config);
            let language = stt_language.unwrap_or(session.language);
            session.language = language;
            let audio = self.synthesize(&reply, language);
            return Ok(DialogTurn {
                caller_text: transcript.to_string(),
                reply_text: reply,
                audio_frames: audio,
                epoch: session.epoch,
                tool_results: vec![],
                outcome,
                language,
                safety_floor: true,
                guardrail_applied: false,
            });
        }

        // 2. Language follows the caller, but only on evidence —
        // a bare "yes" must not flip a Telugu call to English.
        let language = stt_language
            .or_else(|| langdetect::detect_with_evidence(transcript))
            .unwrap_or(session.language);
        session.language = language;

        // 3. LLM + tools.
        let reply = self.llm.complete(
            &system_prompt(&self.config),
            &self.history,
            transcript,
            &tool_schemas(),
        )?;
        let mut tool_results = Vec::new();
        let mut outcome = TurnOutcome::Continue;
        for call in &reply.tool_calls {
            let result = self.executor.execute(&self.config, call);
            if call.name == "confirm_booking" && result.ok {
                if let Some(reference) = &result.booking_reference {
                    outcome = TurnOutcome::Booked {
                        reference: reference.clone(),
                    };
                }
            }
            if call.name == "handoff_to_staff" {
                outcome = TurnOutcome::TransferredToHuman;
            }
            tool_results.push(result);
        }

        // Compose reply: tool messages take precedence (deterministic),
        // then LLM text; both pass the guardrail filter.
        let mut text = if !tool_results.is_empty() {
            tool_results
                .iter()
                .map(|r| r.message.clone())
                .collect::<Vec<_>>()
                .join(" ")
        } else if !reply.text.is_empty() {
            reply.text.clone()
        } else {
            script(ClinicIntent::Unknown, &self.config)
        };
        // Approved-data enquiries are answered from clinic config
        // verbatim — the LLM never paraphrases timings, location,
        // or fees (no assumed facts).
        if tool_results.is_empty()
            && matches!(
                intent,
                ClinicIntent::Fees | ClinicIntent::Timings | ClinicIntent::Location
            )
        {
            text = script(intent, &self.config);
        }
        let (text, guardrail_applied) = guardrail_filter(&text, &self.config);
        if guardrail_applied {
            outcome = TurnOutcome::TransferredToHuman;
        }

        self.history.push(("user".into(), transcript.to_string()));
        self.history.push(("assistant".into(), text.clone()));
        if self.history.len() > 40 {
            self.history.drain(0..10);
        }

        let audio = self.synthesize(&text, language);
        Ok(DialogTurn {
            caller_text: transcript.to_string(),
            reply_text: text,
            audio_frames: audio,
            epoch: session.epoch,
            tool_results,
            outcome,
            language,
            safety_floor: false,
            guardrail_applied,
        })
    }

    /// Full audio-in path: STT → utterance handling.
    pub fn handle_audio<S: crate::providers::SttProvider + ?Sized>(
        &mut self,
        session: &mut CallSession,
        stt: &S,
        pcm16: &[i16],
    ) -> Result<DialogTurn, ProviderError> {
        let transcript = stt.transcribe(pcm16, Some(session.language))?;
        if transcript.text.trim().is_empty() {
            let reply =
                "Sorry, I could not hear that clearly. Could you please repeat?".to_string();
            let audio = self.synthesize(&reply, session.language);
            return Ok(DialogTurn {
                caller_text: transcript.text.clone(),
                reply_text: reply,
                audio_frames: audio,
                epoch: session.epoch,
                tool_results: vec![],
                outcome: TurnOutcome::Continue,
                language: session.language,
                safety_floor: false,
                guardrail_applied: false,
            });
        }
        self.handle_utterance(session, &transcript.text, Some(transcript.language))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::providers::{FakeLlm, FakeStt, FakeTts};

    fn engine() -> DialogEngine {
        DialogEngine::new(
            ClinicConfig::demo(),
            Box::new(FakeLlm::for_config(&ClinicConfig::demo())),
            Box::new(FakeTts),
        )
    }

    fn session() -> CallSession {
        let mut s = CallSession::new("test-call", Language::EnIn);
        s.answer().unwrap();
        s.greeting_done().unwrap();
        s
    }

    #[test]
    fn golden_booking_english() {
        let mut e = engine();
        let mut s = session();
        let t = e
            .handle_utterance(
                &mut s,
                "I want to book an appointment with dr rao tomorrow",
                None,
            )
            .unwrap();
        assert!(t.reply_text.contains("Available times"), "{}", t.reply_text);
        let t = e
            .handle_utterance(
                &mut s,
                "ten thirty, my name is Asha, phone nine eight seven six five four three two one zero, dr rao tomorrow",
                None,
            )
            .unwrap();
        assert!(t.reply_text.contains("Shall I confirm"), "{}", t.reply_text);
        let t = e.handle_utterance(&mut s, "yes confirm", None).unwrap();
        assert_eq!(
            t.outcome,
            TurnOutcome::Booked {
                reference: "APT-0001".into()
            }
        );
        assert!(!t.audio_frames.is_empty());
    }

    #[test]
    fn golden_booking_hindi_codemix() {
        let mut e = engine();
        let mut s = session();
        let t = e
            .handle_utterance(&mut s, "kal dr rao ke paas appointment chahiye", None)
            .unwrap();
        assert_eq!(t.language, Language::HiIn);
        assert!(t.reply_text.contains("Available times"), "{}", t.reply_text);
    }

    #[test]
    fn emergency_bypasses_llm() {
        let mut e = engine();
        let mut s = session();
        let t = e
            .handle_utterance(&mut s, "book fast, my father has chest pain", None)
            .unwrap();
        assert!(t.safety_floor);
        assert_eq!(t.outcome, TurnOutcome::EmergencyEscalated);
        assert!(t.reply_text.contains("112"));
        assert!(t.safety_floor); // LLM bypass proven by safety_floor + no tool calls
        assert!(t.tool_results.is_empty());
    }

    #[test]
    fn medical_advice_bypasses_llm() {
        let mut e = engine();
        let mut s = session();
        let t = e
            .handle_utterance(&mut s, "which medicine should I take for fever", None)
            .unwrap();
        assert!(t.safety_floor);
        assert_eq!(t.outcome, TurnOutcome::TransferredToHuman);
        assert!(t.tool_results.is_empty());
    }

    #[test]
    fn guardrail_blocks_llm_medical_advice() {
        let mut llm = FakeLlm::for_config(&ClinicConfig::demo());
        llm.forced_text = Some("You should take paracetamol 500 mg twice a day.".into());
        let mut e = DialogEngine::new(ClinicConfig::demo(), Box::new(llm), Box::new(FakeTts));
        let mut s = session();
        let t = e
            .handle_utterance(&mut s, "I have a question", None)
            .unwrap();
        assert!(t.guardrail_applied);
        assert!(!t.reply_text.contains("paracetamol"));
        assert_eq!(t.outcome, TurnOutcome::TransferredToHuman);
    }

    #[test]
    fn guardrail_blocks_invented_fees() {
        let mut llm = FakeLlm::for_config(&ClinicConfig::demo());
        llm.forced_text = Some("The consultation fee is ₹500 only.".into());
        let mut e = DialogEngine::new(ClinicConfig::demo(), Box::new(llm), Box::new(FakeTts));
        let mut s = session();
        let t = e
            .handle_utterance(&mut s, "tell me about the clinic", None)
            .unwrap();
        assert!(t.guardrail_applied);
        assert!(!t.reply_text.contains("500"));
    }

    #[test]
    fn audio_path_with_fake_stt() {
        let mut e = engine();
        let mut s = session();
        let stt = FakeStt::from_texts(&["book dr iyer tomorrow"], Language::EnIn);
        let t = e.handle_audio(&mut s, &stt, &[1000i16; 320]).unwrap();
        assert!(t.reply_text.contains("Available times"), "{}", t.reply_text);
        // Empty transcript -> reprompt, no crash.
        let stt = FakeStt::from_texts(&[], Language::EnIn);
        let t = e.handle_audio(&mut s, &stt, &[0i16; 320]).unwrap();
        assert!(t.reply_text.contains("repeat"));
    }

    #[test]
    fn concurrent_calls_share_schedule_without_lost_bookings() {
        let shared = std::sync::Arc::new(std::sync::Mutex::new(va_clinic::Schedule::new()));
        let run = |shared: std::sync::Arc<std::sync::Mutex<va_clinic::Schedule>>,
                   slot: &str,
                   name: &str| {
            let cfg = ClinicConfig::demo();
            let mut e = DialogEngine::with_shared_schedule(
                cfg.clone(),
                Box::new(FakeLlm::for_config(&cfg)),
                Box::new(FakeTts),
                shared,
            );
            let mut s = session();
            e.handle_utterance(&mut s, "book dr rao tomorrow", None)
                .unwrap();
            e.handle_utterance(
                &mut s,
                &format!("{slot}, my name is {name}, phone nine eight seven six five four three two one zero, dr rao tomorrow"),
                None,
            )
            .unwrap();
            e.handle_utterance(&mut s, "yes confirm", None)
                .unwrap()
                .outcome
        };
        let h1 = std::thread::spawn({
            let s = shared.clone();
            move || run(s, "ten", "Asha")
        });
        let h2 = std::thread::spawn({
            let s = shared.clone();
            move || run(s, "eleven", "Meena")
        });
        let o1 = h1.join().unwrap();
        let o2 = h2.join().unwrap();
        assert!(matches!(o1, TurnOutcome::Booked { .. }), "{o1:?}");
        assert!(matches!(o2, TurnOutcome::Booked { .. }), "{o2:?}");
        assert_eq!(shared.lock().unwrap().bookings().len(), 2);
    }

    #[test]
    fn cancel_flow_with_identity() {
        let mut e = engine();
        let mut s = session();
        e.handle_utterance(&mut s, "book dr rao tomorrow", None)
            .unwrap();
        e.handle_utterance(
            &mut s,
            "ten, my name is Asha, phone nine eight seven six five four three two one zero, dr rao tomorrow",
            None,
        )
        .unwrap();
        e.handle_utterance(&mut s, "yes confirm", None).unwrap();
        let t = e
            .handle_utterance(
                &mut s,
                "cancel APT-0001, phone nine eight seven six five four three two one zero",
                None,
            )
            .unwrap();
        assert!(t.reply_text.contains("Cancelled"), "{}", t.reply_text);
    }
}
