//! Call detail records + budget admission.
//!
//! Every call — fake or real — leaves a CDR with masked numbers, the
//! outcome, and an estimated cost from the same rates the
//! `BudgetGuard` uses. Paid providers are admitted only when the
//! guard allows the estimated first minute; at zero budget that means
//! fake calls only, which is exactly the trial rehearsal mode.

use crate::{Provider, TelephonyError};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use va_core::BudgetGuard;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum CallOutcome {
    Completed,
    CallerHungUp,
    TransferredToHuman,
    EmergencyEscalated,
    BudgetRefused,
    Failed(String),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CallRecord {
    pub call_id: String,
    pub provider: Provider,
    /// Masked at write time — raw numbers never reach storage/logs.
    pub from_masked: String,
    pub to_masked: String,
    pub started_unix: u64,
    pub ended_unix: Option<u64>,
    pub turns: u32,
    pub outcome: Option<CallOutcome>,
    pub estimated_cost_paise: u64,
    pub booking_reference: Option<String>,
}

impl CallRecord {
    pub fn new(call_id: &str, provider: Provider, from: &str, to: &str, started_unix: u64) -> Self {
        Self {
            call_id: call_id.into(),
            provider,
            from_masked: va_core::mask_phone(from),
            to_masked: va_core::mask_phone(to),
            started_unix,
            ended_unix: None,
            turns: 0,
            outcome: None,
            estimated_cost_paise: 0,
            booking_reference: None,
        }
    }

    pub fn duration_secs(&self) -> u64 {
        self.ended_unix
            .map(|end| end.saturating_sub(self.started_unix))
            .unwrap_or(0)
    }

    /// Close the record and price it at published rates (telephony:
    /// Plivo/Exotel India 38p/min; Twilio US inbound + Media Streams
    /// ≈110p/min; Sarvam STT 49p/min, TTS 200p/1k chars).
    /// Fake calls are priced at zero.
    pub fn finish(&mut self, ended_unix: u64, outcome: CallOutcome, bot_chars: u64) {
        self.ended_unix = Some(ended_unix);
        self.outcome = Some(outcome);
        self.estimated_cost_paise = if self.provider.is_paid() {
            BudgetGuard::estimate_call_paise(
                self.duration_secs() as f64 / 60.0,
                telephony_paise_per_min(self.provider),
                49,
                bot_chars,
                200,
                30 * self.turns as u64,
            )
        } else {
            0
        };
    }
}

/// Telephony rate estimate per minute, in paise, by provider.
pub fn telephony_paise_per_min(provider: Provider) -> u64 {
    match provider {
        Provider::Plivo | Provider::Exotel => 38,
        // Twilio US inbound ~$0.0085/min + Media Streams ~$0.0044/min
        // ≈ $0.0129/min ≈ 110 paise at ₹85/$.
        Provider::Twilio => 110,
        Provider::Fake => 0,
    }
}

/// Admit a call: fake always; paid only if the guard can cover the
/// estimated first minute at published rates.
pub fn admit_call(provider: Provider, guard: &BudgetGuard) -> Result<(), TelephonyError> {
    if !provider.is_paid() {
        return Ok(());
    }
    let first_minute =
        BudgetGuard::estimate_call_paise(1.0, telephony_paise_per_min(provider), 49, 300, 200, 30);
    if guard.can_spend(first_minute, 0, 0) {
        Ok(())
    } else {
        Err(TelephonyError::BudgetBlocked)
    }
}

#[derive(Debug, Default)]
pub struct CdrStore {
    records: HashMap<String, CallRecord>,
    order: Vec<String>,
}

impl CdrStore {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn insert(&mut self, record: CallRecord) {
        self.order.push(record.call_id.clone());
        self.records.insert(record.call_id.clone(), record);
    }

    pub fn get_mut(&mut self, call_id: &str) -> Option<&mut CallRecord> {
        self.records.get_mut(call_id)
    }

    pub fn list(&self) -> Vec<&CallRecord> {
        self.order
            .iter()
            .filter_map(|id| self.records.get(id))
            .collect()
    }

    pub fn total_estimated_cost_paise(&self) -> u64 {
        self.records.values().map(|r| r.estimated_cost_paise).sum()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zero_budget_admits_fake_and_refuses_paid() {
        let guard = BudgetGuard::default();
        assert!(admit_call(Provider::Fake, &guard).is_ok());
        assert_eq!(
            admit_call(Provider::Plivo, &guard),
            Err(TelephonyError::BudgetBlocked)
        );
        assert_eq!(
            admit_call(Provider::Exotel, &guard),
            Err(TelephonyError::BudgetBlocked)
        );
    }

    #[test]
    fn trial_budget_admits_paid_within_caps() {
        let guard = BudgetGuard {
            period_cap_paise: 100_000, // ₹1,000 trial credit
            spent_paise: 0,
            per_call_cap_paise: 600,
            per_call_max_minutes: 5,
        };
        assert!(admit_call(Provider::Plivo, &guard).is_ok());
    }

    #[test]
    fn cdr_masks_numbers_and_prices_paid_calls() {
        let mut rec = CallRecord::new(
            "c1",
            Provider::Plivo,
            "+91 98765 43210",
            "+918047123456",
            1000,
        );
        assert_eq!(rec.from_masked, "+***10");
        rec.turns = 4;
        rec.finish(1000 + 180, CallOutcome::Completed, 1000);
        assert_eq!(rec.duration_secs(), 180);
        // 3 min: telephony 114 + STT 147 + TTS 200 + LLM 30*4=120
        assert_eq!(rec.estimated_cost_paise, 114 + 147 + 200 + 120);

        let mut fake =
            CallRecord::new("c2", Provider::Fake, "+919876543210", "+918047123456", 1000);
        fake.finish(1180, CallOutcome::Completed, 1000);
        assert_eq!(fake.estimated_cost_paise, 0);
    }

    #[test]
    fn store_lists_in_call_order_and_totals_cost() {
        let mut store = CdrStore::new();
        let mut a = CallRecord::new("a", Provider::Plivo, "+919876543210", "+918047123456", 0);
        a.finish(60, CallOutcome::Completed, 0);
        store.insert(a);
        store.insert(CallRecord::new(
            "b",
            Provider::Fake,
            "+919876543210",
            "+918047123456",
            0,
        ));
        let ids: Vec<&str> = store.list().iter().map(|r| r.call_id.as_str()).collect();
        assert_eq!(ids, vec!["a", "b"]);
        assert!(store.total_estimated_cost_paise() > 0);
    }
}
