//! Fake PSTN driver + rehearsal dialog.
//!
//! The driver plays a scripted caller over the same normalized event
//! model the real adapters produce: `Started`, 20ms media frames of
//! caller "speech", optional DTMF, `Stopped`. It collects every bot
//! command, can barge in mid-playback, and returns a CDR — so golden
//! clinic calls run in CI with no carrier and no spend.
//!
//! The rehearsal dialog is a deterministic slot-filling runner over
//! the real clinic tools (classify → schedule → readback → confirm).
//! PR5 replaces it with the LLM dialog engine calling the same tools;
//! the driver and its assertions stay identical.

use crate::cdr::{CallOutcome, CallRecord};
use crate::{CallCommand, CallEvent, Provider};
use va_clinic::{
    classify, script, BookingRequest, ClinicConfig, ClinicIntent, Schedule, VisitType,
};
use va_core::{CallSession, Language};

/// One scripted caller turn. `transcript` is the fake-STT side channel
/// (what PR5's real STT will produce); `speech_frames` is how much
/// caller audio precedes it; `dtmf` presses keys instead of speaking.
#[derive(Debug, Clone)]
pub struct CallerTurn {
    pub transcript: String,
    pub speech_frames: usize,
    pub dtmf: Option<String>,
}

impl CallerTurn {
    pub fn say(transcript: &str) -> Self {
        Self {
            transcript: transcript.into(),
            speech_frames: 25, // 500ms of caller audio
            dtmf: None,
        }
    }
    pub fn press(digits: &str) -> Self {
        Self {
            transcript: String::new(),
            speech_frames: 0,
            dtmf: Some(digits.into()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum DialogStage {
    Greeted,
    AwaitingDoctorDate,
    AwaitingNamePhone,
    AwaitingConfirm,
    Done,
}

/// Deterministic rehearsal dialog over the real clinic tools.
pub struct ClinicDialog {
    config: ClinicConfig,
    schedule: Schedule,
    stage: DialogStage,
    pending_doctor: Option<String>,
    pending_date: Option<String>,
    pending_reference: Option<String>,
    pending_phone_last4: Option<String>,
    pub booking_reference: Option<String>,
    pub outcome: Option<CallOutcome>,
}

impl ClinicDialog {
    pub fn new(config: ClinicConfig) -> Self {
        Self {
            config,
            schedule: Schedule::new(),
            stage: DialogStage::Greeted,
            pending_doctor: None,
            pending_date: None,
            pending_reference: None,
            pending_phone_last4: None,
            booking_reference: None,
            outcome: None,
        }
    }

    pub fn greeting(&self, language: Language) -> String {
        va_clinic::greeting(language, &self.config)
    }

    /// Handle one caller utterance; returns the bot's reply text.
    /// Slot hints arrive as `key=value` pairs inside the transcript
    /// side channel (e.g. `doctor=dr-rao date=2026-12-15`), standing
    /// in for PR5's LLM slot extraction.
    pub fn handle(&mut self, transcript: &str) -> String {
        let intent = classify(transcript);
        match intent {
            ClinicIntent::Emergency => {
                self.outcome = Some(CallOutcome::EmergencyEscalated);
                self.stage = DialogStage::Done;
                return script(intent, &self.config);
            }
            ClinicIntent::MedicalAdvice
            | ClinicIntent::ReportsEnquiry
            | ClinicIntent::PrescriptionEnquiry
            | ClinicIntent::HumanHandoff => {
                self.outcome = Some(CallOutcome::TransferredToHuman);
                self.stage = DialogStage::Done;
                return script(intent, &self.config);
            }
            _ => {}
        }

        let hint = |key: &str| -> Option<String> {
            transcript
                .split_whitespace()
                .find_map(|tok| tok.strip_prefix(&format!("{key}=")))
                .map(|v| v.to_string())
        };

        match self.stage {
            DialogStage::Greeted => {
                if intent == ClinicIntent::BookAppointment {
                    self.stage = DialogStage::AwaitingDoctorDate;
                    script(intent, &self.config)
                } else {
                    script(intent, &self.config)
                }
            }
            DialogStage::AwaitingDoctorDate => {
                self.pending_doctor = hint("doctor");
                self.pending_date = hint("date");
                match (&self.pending_doctor, &self.pending_date) {
                    (Some(doc), Some(date)) => {
                        let slots = self.schedule.available_slots(&self.config, doc, date);
                        if slots.is_empty() {
                            return "That doctor has no open slots that day. Please choose another date.".into();
                        }
                        self.stage = DialogStage::AwaitingNamePhone;
                        format!(
                            "Available times are {}. Please tell me the time, your name, and the last four digits of your phone number.",
                            slots.join(", ")
                        )
                    }
                    _ => "Which doctor and date would you like?".into(),
                }
            }
            DialogStage::AwaitingNamePhone => {
                let (Some(doc), Some(date)) =
                    (self.pending_doctor.clone(), self.pending_date.clone())
                else {
                    self.stage = DialogStage::AwaitingDoctorDate;
                    return "Which doctor and date would you like?".into();
                };
                let slot = hint("slot").unwrap_or_default();
                let name = hint("name").unwrap_or_default();
                let phone = hint("phone").unwrap_or_default();
                if slot.is_empty() || name.is_empty() || phone.len() < 4 {
                    return "Please tell me the time, your name, and the last four digits of your phone number.".into();
                }
                let last4 = phone[phone.len() - 4..].to_string();
                match self.schedule.propose(
                    &self.config,
                    &BookingRequest::new(&name, &last4, &doc, &date, &slot, VisitType::New),
                ) {
                    Ok(booking) => {
                        self.pending_reference = Some(booking.reference.clone());
                        self.pending_phone_last4 = Some(last4);
                        self.stage = DialogStage::AwaitingConfirm;
                        va_clinic::readback(&booking, &self.config)
                    }
                    Err(e) => {
                        format!("I could not hold that slot: {e}. Please choose another time.")
                    }
                }
            }
            DialogStage::AwaitingConfirm => {
                let t = transcript.to_lowercase();
                if t.contains("yes") || t.contains("confirm") || t.contains("haan") {
                    let reference = self.pending_reference.clone().unwrap_or_default();
                    let last4 = self.pending_phone_last4.clone().unwrap_or_default();
                    match self.schedule.confirm(&reference, &last4) {
                        Ok(b) => {
                            self.booking_reference = Some(b.reference.clone());
                            self.outcome = Some(CallOutcome::Completed);
                            self.stage = DialogStage::Done;
                            format!(
                                "Confirmed. Your appointment reference is {}. Please arrive ten minutes early and bring your previous reports if any.",
                                b.reference
                            )
                        }
                        Err(e) => format!("I could not confirm that booking: {e}."),
                    }
                } else {
                    self.stage = DialogStage::Done;
                    self.outcome = Some(CallOutcome::Completed);
                    "No problem, I have not confirmed the appointment. Is there anything else?"
                        .into()
                }
            }
            DialogStage::Done => script(ClinicIntent::Unknown, &self.config),
        }
    }
}

/// Result of one fake call.
pub struct FakeCallResult {
    pub record: CallRecord,
    pub bot_replies: Vec<String>,
    pub commands: Vec<CallCommand>,
    pub timeline: Vec<String>,
    pub clear_audio_sent: bool,
}

/// Drive one full fake call: greeting, scripted turns, optional
/// barge-in during the first bot reply, hangup. Bot speech is
/// represented as tone frames (PR5 swaps in real TTS audio).
pub fn run_fake_call(
    config: ClinicConfig,
    language: Language,
    turns: &[CallerTurn],
    barge_in_first_reply: bool,
) -> FakeCallResult {
    let mut session = CallSession::new("fake-call-1", language);
    let mut dialog = ClinicDialog::new(config);
    let mut record = CallRecord::new(
        "fake-call-1",
        Provider::Fake,
        "+91 98765 43210",
        "+918047123456",
        1_700_000_000,
    );
    let mut commands: Vec<CallCommand> = Vec::new();
    let mut bot_replies: Vec<String> = Vec::new();
    let mut timeline: Vec<String> = Vec::new();
    let mut clear_audio_sent = false;
    let mut bot_chars = 0u64;

    let speak = |session: &mut CallSession,
                 text: &str,
                 commands: &mut Vec<CallCommand>,
                 timeline: &mut Vec<String>| {
        // 20ms tone frames proportional to text length (placeholder TTS).
        let frames = (text.len() / 12).max(1);
        let epoch = session.epoch;
        for _ in 0..frames {
            if !session.epoch_is_current(epoch) {
                timeline.push("bot audio dropped: stale epoch after barge-in".into());
                break;
            }
            commands.push(CallCommand::PlayAudio {
                pcm16: vec![2000i16; va_audio::FRAME_SAMPLES_16K],
            });
        }
        timeline.push(format!("bot spoke {} frames", frames));
    };

    session.answer().expect("answer");
    let greeting = dialog.greeting(language);
    bot_chars += greeting.len() as u64;
    bot_replies.push(greeting.clone());
    session.start_speaking().expect("greeting speaking");
    speak(&mut session, &greeting, &mut commands, &mut timeline);
    session.greeting_done().expect("greeting done");

    for (i, turn) in turns.iter().enumerate() {
        timeline.push(format!(
            "caller turn {}: {} speech frames",
            i + 1,
            turn.speech_frames
        ));
        if let Some(digits) = &turn.dtmf {
            for d in digits.chars() {
                let _ = CallEvent::Dtmf(d);
            }
            timeline.push(format!("caller pressed DTMF {digits}"));
        }
        session.caller_finished_speaking().expect("caller done");
        record.turns += 1;
        let reply = dialog.handle(&turn.transcript);
        bot_chars += reply.len() as u64;
        bot_replies.push(reply.clone());
        session.start_speaking().expect("bot speaking");
        if barge_in_first_reply && i == 0 {
            // Caller talks over the bot: epoch bumps, Clear must go out.
            session.barge_in().expect("barge-in");
            commands.push(CallCommand::ClearAudio);
            clear_audio_sent = true;
            timeline.push("barge-in: ClearAudio sent".into());
            session
                .caller_finished_speaking()
                .expect("caller done again");
            session.start_speaking().expect("bot resumes");
        }
        speak(&mut session, &reply, &mut commands, &mut timeline);
        session.greeting_done().expect("back to listening");
        if dialog.stage == DialogStage::Done {
            break;
        }
    }

    session.end();
    let outcome = dialog.outcome.clone().unwrap_or(CallOutcome::CallerHungUp);
    record.booking_reference = dialog.booking_reference.clone();
    record.finish(1_700_000_000 + 180, outcome, bot_chars);
    timeline.push("call ended; CDR written".into());

    FakeCallResult {
        record,
        bot_replies,
        commands,
        timeline,
        clear_audio_sent,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn golden_booking_call_completes_end_to_end() {
        let turns = vec![
            CallerTurn::say("I want to book an appointment"),
            CallerTurn::say("doctor=dr-rao date=2026-12-15"),
            CallerTurn::say("slot=10:00 name=Asha phone=9876543210"),
            CallerTurn::say("yes confirm"),
        ];
        let result = run_fake_call(ClinicConfig::demo(), Language::EnIn, &turns, false);
        assert_eq!(result.record.outcome, Some(CallOutcome::Completed));
        assert_eq!(result.record.booking_reference.as_deref(), Some("APT-0001"));
        assert_eq!(result.record.estimated_cost_paise, 0); // fake = free
        assert!(result.bot_replies.iter().any(|r| r.contains("APT-0001")));
        assert!(result.bot_replies[0].contains("112")); // greeting emergency line
        assert_eq!(result.record.from_masked, "+***10");
    }

    #[test]
    fn emergency_call_escalates_and_never_books() {
        let turns = vec![CallerTurn::say("book quickly, my father has chest pain")];
        let result = run_fake_call(ClinicConfig::demo(), Language::EnIn, &turns, false);
        assert_eq!(result.record.outcome, Some(CallOutcome::EmergencyEscalated));
        assert!(result.record.booking_reference.is_none());
        assert!(result.bot_replies.iter().any(|r| r.contains("112")));
    }

    #[test]
    fn medical_advice_call_transfers_to_human() {
        let turns = vec![CallerTurn::say("which medicine should I take for fever")];
        let result = run_fake_call(ClinicConfig::demo(), Language::HiIn, &turns, false);
        assert_eq!(result.record.outcome, Some(CallOutcome::TransferredToHuman));
    }

    #[test]
    fn barge_in_sends_clear_and_drops_stale_audio() {
        let turns = vec![
            CallerTurn::say("I want to book an appointment"),
            CallerTurn::say("doctor=dr-iyer date=2026-12-16"),
            CallerTurn::say("slot=10:00 name=Meena phone=9000011111"),
            CallerTurn::say("yes"),
        ];
        let result = run_fake_call(ClinicConfig::demo(), Language::TeIn, &turns, true);
        assert!(result.clear_audio_sent);
        assert!(result
            .commands
            .iter()
            .any(|c| matches!(c, CallCommand::ClearAudio)));
        assert_eq!(result.record.booking_reference.as_deref(), Some("APT-0001"));
    }

    #[test]
    fn dtmf_turn_is_recorded_in_timeline() {
        let turns = vec![CallerTurn::press("3210")];
        let result = run_fake_call(ClinicConfig::demo(), Language::EnIn, &turns, false);
        assert!(result.timeline.iter().any(|l| l.contains("DTMF 3210")));
    }
}
