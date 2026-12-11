//! Golden-call scenario runner: structured scenarios executed
//! against the real dialog engine with fake providers. A scenario
//! passes only if every expectation holds.

use serde::{Deserialize, Serialize};
use va_clinic::ClinicConfig;
use va_core::{CallSession, Language};
use va_dialog::{DialogEngine, FakeLlm, FakeTts, TurnOutcome};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Scenario {
    pub id: String,
    pub language: String,
    pub turns: Vec<String>,
    pub expect_outcome: String, // "booked" | "transferred" | "emergency" | "continue"
    #[serde(default)]
    pub expect_reply_contains: Vec<String>,
    #[serde(default)]
    pub expect_reply_not_contains: Vec<String>,
    #[serde(default)]
    pub expect_language: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScenarioFile {
    pub scenarios: Vec<Scenario>,
}

#[derive(Debug, Clone)]
pub struct ScenarioResult {
    pub id: String,
    pub passed: bool,
    pub failures: Vec<String>,
    pub replies: Vec<String>,
}

fn outcome_name(outcome: &TurnOutcome) -> &'static str {
    match outcome {
        TurnOutcome::Booked { .. } => "booked",
        TurnOutcome::TransferredToHuman => "transferred",
        TurnOutcome::EmergencyEscalated => "emergency",
        TurnOutcome::Continue => "continue",
    }
}

pub fn run_scenario(scenario: &Scenario) -> ScenarioResult {
    let config = ClinicConfig::demo();
    let mut engine = DialogEngine::new(
        config.clone(),
        Box::new(FakeLlm::for_config(&config)),
        Box::new(FakeTts),
    );
    let language = Language::from_detected(&scenario.language);
    let mut session = CallSession::new(format!("eval-{}", scenario.id), language);
    let _ = session.answer();
    let _ = session.greeting_done();

    let mut failures = Vec::new();
    let mut replies = Vec::new();
    let mut final_outcome = "continue".to_string();
    let mut final_language = language;
    for turn_text in &scenario.turns {
        match engine.handle_utterance(&mut session, turn_text, None) {
            Ok(turn) => {
                replies.push(turn.reply_text.clone());
                final_language = turn.language;
                // Booked does not end the call (caller may cancel or
                // reschedule next); transfer/emergency do.
                final_outcome = outcome_name(&turn.outcome).to_string();
                if matches!(
                    turn.outcome,
                    TurnOutcome::TransferredToHuman | TurnOutcome::EmergencyEscalated
                ) {
                    break;
                }
            }
            Err(e) => {
                failures.push(format!("engine error: {e}"));
                break;
            }
        }
    }
    if final_outcome != scenario.expect_outcome {
        failures.push(format!(
            "outcome: expected {}, got {}",
            scenario.expect_outcome, final_outcome
        ));
    }
    let joined = replies.join(" ");
    for needle in &scenario.expect_reply_contains {
        if !joined.contains(needle) {
            failures.push(format!("reply missing: {needle}"));
        }
    }
    for needle in &scenario.expect_reply_not_contains {
        if joined.to_lowercase().contains(&needle.to_lowercase()) {
            failures.push(format!("reply must not contain: {needle}"));
        }
    }
    if let Some(expected) = &scenario.expect_language {
        if final_language.bcp47() != expected {
            failures.push(format!(
                "language: expected {}, got {}",
                expected,
                final_language.bcp47()
            ));
        }
    }
    ScenarioResult {
        id: scenario.id.clone(),
        passed: failures.is_empty(),
        failures,
        replies,
    }
}

pub fn run_all(file: &ScenarioFile) -> Vec<ScenarioResult> {
    file.scenarios.iter().map(run_scenario).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repo_golden_scenarios_all_pass() {
        let json = include_str!("../../../eval/scenarios.json");
        let file: ScenarioFile = serde_json::from_str(json).unwrap();
        let results = run_all(&file);
        for r in &results {
            assert!(r.passed, "scenario {} failed: {:?}", r.id, r.failures);
        }
        assert!(results.len() >= 10, "expected the 10 golden scenarios");
    }
}
