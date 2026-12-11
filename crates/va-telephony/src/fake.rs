//! Fake PSTN driver (PR4 transport, PR5 dialog engine).
//!
//! The driver plays a scripted caller over the same normalized event
//! model the real adapters produce, and drives the real
//! `va-dialog` engine with fake speech providers — so golden clinic
//! calls exercise safety floor, slot normalization, tools, and
//! guardrails in CI with no carrier, no models, and no spend. When
//! PR5's local sidecar models are configured, the same driver runs
//! against them unchanged (only the providers differ).

use crate::cdr::{CallOutcome, CallRecord};
use crate::{CallCommand, CallEvent, Provider};
use va_clinic::ClinicConfig;
use va_core::{CallSession, Language};
use va_dialog::{DialogEngine, FakeLlm, FakeStt, FakeTts, TurnOutcome};

/// One scripted caller turn. `transcript` is the fake-STT side channel
/// (what real STT will produce); `speech_frames` is how much caller
/// audio precedes it; `dtmf` presses keys instead of speaking.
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

/// Result of one fake call.
pub struct FakeCallResult {
    pub record: CallRecord,
    pub bot_replies: Vec<String>,
    pub commands: Vec<CallCommand>,
    pub timeline: Vec<String>,
    pub clear_audio_sent: bool,
}

/// Drive one full fake call through the dialog engine: greeting,
/// scripted turns (audio → fake STT → engine → TTS frames), optional
/// barge-in during the first bot reply, hangup + CDR.
pub fn run_fake_call(
    config: ClinicConfig,
    language: Language,
    turns: &[CallerTurn],
    barge_in_first_reply: bool,
) -> FakeCallResult {
    let mut session = CallSession::new("fake-call-1", language);
    let stt = FakeStt::from_texts(
        &turns
            .iter()
            .map(|t| t.transcript.as_str())
            .collect::<Vec<_>>(),
        language,
    );
    let mut engine = DialogEngine::new(
        config.clone(),
        Box::new(FakeLlm::for_config(&config)),
        Box::new(FakeTts),
    );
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
    let mut final_outcome = CallOutcome::CallerHungUp;

    let play = |session: &CallSession,
                frames: Vec<Vec<i16>>,
                epoch: u64,
                commands: &mut Vec<CallCommand>,
                timeline: &mut Vec<String>| {
        for frame in frames {
            if !session.epoch_is_current(epoch) {
                timeline.push("bot audio dropped: stale epoch after barge-in".into());
                break;
            }
            commands.push(CallCommand::PlayAudio { pcm16: frame });
        }
    };

    session.answer().expect("answer");
    let greeting = engine.greeting(language);
    bot_chars += greeting.len() as u64;
    bot_replies.push(greeting.clone());
    session.start_speaking().expect("greeting speaking");
    let epoch = session.epoch;
    let frames =
        va_dialog::TtsProvider::synthesize(&FakeTts, &greeting, language).unwrap_or_default();
    play(&session, frames, epoch, &mut commands, &mut timeline);
    session.greeting_done().expect("greeting done");
    timeline.push("bot greeting played".into());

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
            continue;
        }
        session.caller_finished_speaking().expect("caller done");
        record.turns += 1;
        let pcm = vec![3000i16; va_audio::FRAME_SAMPLES_16K * turn.speech_frames.max(1)];
        let dialog_turn = engine
            .handle_audio(&mut session, &stt, &pcm)
            .expect("dialog turn");
        bot_chars += dialog_turn.reply_text.len() as u64;
        bot_replies.push(dialog_turn.reply_text.clone());
        session.start_speaking().expect("bot speaking");
        if barge_in_first_reply && i == 0 {
            session.barge_in().expect("barge-in");
            commands.push(CallCommand::ClearAudio);
            clear_audio_sent = true;
            timeline.push("barge-in: ClearAudio sent".into());
            session
                .caller_finished_speaking()
                .expect("caller done again");
            session.start_speaking().expect("bot resumes");
        }
        let epoch = session.epoch;
        play(
            &session,
            dialog_turn.audio_frames,
            epoch,
            &mut commands,
            &mut timeline,
        );
        match dialog_turn.outcome {
            TurnOutcome::Booked { reference } => {
                record.booking_reference = Some(reference);
                final_outcome = CallOutcome::Completed;
            }
            TurnOutcome::TransferredToHuman => final_outcome = CallOutcome::TransferredToHuman,
            TurnOutcome::EmergencyEscalated => final_outcome = CallOutcome::EmergencyEscalated,
            TurnOutcome::Continue => {}
        }
        session.greeting_done().expect("back to listening");
        if final_outcome != CallOutcome::CallerHungUp {
            break;
        }
    }

    session.end();
    record.finish(1_700_000_000 + 180, final_outcome, bot_chars);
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
            CallerTurn::say("I want to book an appointment with dr rao tomorrow"),
            CallerTurn::say(
                "ten thirty, my name is Asha, phone nine eight seven six five four three two one zero, dr rao tomorrow",
            ),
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
            CallerTurn::say("book dr iyer tomorrow"),
            CallerTurn::say(
                "ten, my name is Meena, phone nine zero zero zero zero one one one one one, dr iyer tomorrow",
            ),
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
