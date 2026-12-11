//! Clinic tools: JSON schemas for the LLM + deterministic executor.
//!
//! The LLM only *proposes* tool calls. Execution, identity checks,
//! and the readback-before-confirm rule live here and in
//! `va-clinic`, so a confused or manipulated model cannot book,
//! reschedule, or cancel anything the domain layer would reject.

use crate::providers::ToolCall;
use va_clinic::{BookingRequest, ClinicConfig, Schedule, VisitType};

#[derive(Debug, Clone, PartialEq)]
pub struct ToolResult {
    pub name: String,
    pub ok: bool,
    pub message: String,
    pub booking_reference: Option<String>,
}

pub fn tool_schemas() -> Vec<serde_json::Value> {
    vec![
        serde_json::json!({
            "type": "function",
            "function": {
                "name": "list_slots",
                "description": "List open appointment slots for a doctor on a date (YYYY-MM-DD).",
                "parameters": {"type": "object", "properties": {
                    "doctor_id": {"type": "string"},
                    "date": {"type": "string"}
                }, "required": ["doctor_id", "date"]}
            }
        }),
        serde_json::json!({
            "type": "function",
            "function": {
                "name": "propose_booking",
                "description": "Hold an appointment slot and read it back to the caller. Never final until confirm_booking after the caller agrees.",
                "parameters": {"type": "object", "properties": {
                    "doctor_id": {"type": "string"},
                    "date": {"type": "string"},
                    "slot": {"type": "string"},
                    "patient_name": {"type": "string"},
                    "phone_last4": {"type": "string"}
                }, "required": ["doctor_id", "date", "slot", "patient_name", "phone_last4"]}
            }
        }),
        serde_json::json!({
            "type": "function",
            "function": {
                "name": "confirm_booking",
                "description": "Finalize the proposed booking after the caller confirmed the readback.",
                "parameters": {"type": "object", "properties": {}}
            }
        }),
        serde_json::json!({
            "type": "function",
            "function": {
                "name": "lookup_booking",
                "description": "Look up a booking by reference + phone last 4 (identity check).",
                "parameters": {"type": "object", "properties": {
                    "reference": {"type": "string"},
                    "phone_last4": {"type": "string"}
                }, "required": ["reference", "phone_last4"]}
            }
        }),
        serde_json::json!({
            "type": "function",
            "function": {
                "name": "cancel_booking",
                "description": "Cancel a booking by reference + phone last 4 (identity check).",
                "parameters": {"type": "object", "properties": {
                    "reference": {"type": "string"},
                    "phone_last4": {"type": "string"}
                }, "required": ["reference", "phone_last4"]}
            }
        }),
        serde_json::json!({
            "type": "function",
            "function": {
                "name": "handoff_to_staff",
                "description": "Transfer the caller to clinic staff. Use for anything clinical, billing disputes, or caller request.",
                "parameters": {"type": "object", "properties": {
                    "reason": {"type": "string"}
                }}
            }
        }),
    ]
}

pub fn system_prompt(config: &ClinicConfig) -> String {
    let doctors: Vec<String> = config
        .doctors
        .iter()
        .map(|d| format!("{} ({}, id {})", d.name, d.department, d.id))
        .collect();
    format!(
        "You are the phone assistant for {clinic}. You help ONLY with appointments and general enquiries (timings, departments, directions). \
         You must never diagnose, interpret symptoms or reports, recommend treatment or medicines, or state a consultation fee amount. \
         For anything clinical, call handoff_to_staff. For emergencies the system handles the caller before you. \
         Doctors: {doctors}. Timings: {timings}. \
         Booking flow: collect doctor, date, slot, patient name, phone last 4; call propose_booking; read the details back; only after the caller agrees, call confirm_booking. \
         Reply in the caller's language. Keep replies short and speakable.",
        clinic = config.clinic_name,
        doctors = doctors.join("; "),
        timings = config.timings,
    )
}

pub struct ToolExecutor {
    /// Shared across concurrent calls: tool execution locks per call,
    /// so two simultaneous callers can never double-book or lose
    /// each other's bookings to a write-back race.
    pub schedule: std::sync::Arc<std::sync::Mutex<Schedule>>,
    pending_reference: Option<String>,
    pending_phone_last4: Option<String>,
    readback_done: bool,
}

impl ToolExecutor {
    pub fn new() -> Self {
        Self::with_schedule(Schedule::new())
    }

    pub fn with_schedule(schedule: Schedule) -> Self {
        Self::with_shared_schedule(std::sync::Arc::new(std::sync::Mutex::new(schedule)))
    }

    pub fn with_shared_schedule(schedule: std::sync::Arc<std::sync::Mutex<Schedule>>) -> Self {
        Self {
            schedule,
            pending_reference: None,
            pending_phone_last4: None,
            readback_done: false,
        }
    }

    pub fn execute(&mut self, config: &ClinicConfig, call: &ToolCall) -> ToolResult {
        let mut schedule = self.schedule.lock().expect("schedule lock");
        let arg = |k: &str| call.arguments[k].as_str().unwrap_or_default().to_string();
        match call.name.as_str() {
            "list_slots" => {
                let slots = schedule.available_slots(config, &arg("doctor_id"), &arg("date"));
                if slots.is_empty() {
                    ToolResult {
                        name: call.name.clone(),
                        ok: false,
                        message: "No open slots for that doctor on that date. Please choose another date or doctor.".into(),
                        booking_reference: None,
                    }
                } else {
                    ToolResult {
                        name: call.name.clone(),
                        ok: true,
                        message: format!(
                            "Available times are {}. Which time suits you?",
                            slots.join(", ")
                        ),
                        booking_reference: None,
                    }
                }
            }
            "propose_booking" => {
                let req = BookingRequest::new(
                    &arg("patient_name"),
                    &arg("phone_last4"),
                    &arg("doctor_id"),
                    &arg("date"),
                    &arg("slot"),
                    VisitType::New,
                );
                match schedule.propose(config, &req) {
                    Ok(booking) => {
                        self.pending_reference = Some(booking.reference.clone());
                        self.pending_phone_last4 = Some(booking.phone_last4.clone());
                        self.readback_done = true;
                        ToolResult {
                            name: call.name.clone(),
                            ok: true,
                            message: va_clinic::readback(&booking, config),
                            booking_reference: Some(booking.reference),
                        }
                    }
                    Err(e) => ToolResult {
                        name: call.name.clone(),
                        ok: false,
                        message: format!("I could not hold that slot: {e}. Please choose another time."),
                        booking_reference: None,
                    },
                }
            }
            "confirm_booking" => {
                // Engine-enforced: no confirm without a prior propose+readback.
                if !self.readback_done {
                    return ToolResult {
                        name: call.name.clone(),
                        ok: false,
                        message: "I need to read the details back first before confirming.".into(),
                        booking_reference: None,
                    };
                }
                let reference = self.pending_reference.clone().unwrap_or_default();
                let last4 = self.pending_phone_last4.clone().unwrap_or_default();
                match schedule.confirm(&reference, &last4) {
                    Ok(b) => {
                        self.readback_done = false;
                        ToolResult {
                            name: call.name.clone(),
                            ok: true,
                            message: format!(
                                "Confirmed. Your appointment reference is {}. Please arrive ten minutes early.",
                                b.reference
                            ),
                            booking_reference: Some(b.reference),
                        }
                    }
                    Err(e) => ToolResult {
                        name: call.name.clone(),
                        ok: false,
                        message: format!("I could not confirm that booking: {e}."),
                        booking_reference: None,
                    },
                }
            }
            "lookup_booking" => match schedule.lookup(&arg("reference"), &arg("phone_last4")) {
                Ok(b) => ToolResult {
                    name: call.name.clone(),
                    ok: true,
                    message: format!(
                        "Found it: {} with the doctor on {} at {}.",
                        b.patient_name, b.date, b.slot
                    ),
                    booking_reference: Some(b.reference.clone()),
                },
                Err(_) => ToolResult {
                    name: call.name.clone(),
                    ok: false,
                    message: "I could not find a booking with that reference and phone number.".into(),
                    booking_reference: None,
                },
            },
            "cancel_booking" => match schedule.cancel(&arg("reference"), &arg("phone_last4")) {
                Ok(b) => ToolResult {
                    name: call.name.clone(),
                    ok: true,
                    message: format!("Cancelled. Appointment {} has been cancelled.", b.reference),
                    booking_reference: Some(b.reference),
                },
                Err(_) => ToolResult {
                    name: call.name.clone(),
                    ok: false,
                    message: "I could not cancel that booking. Please check the reference and phone number.".into(),
                    booking_reference: None,
                },
            },
            "handoff_to_staff" => ToolResult {
                name: call.name.clone(),
                ok: true,
                message: va_clinic::script(va_clinic::ClinicIntent::HumanHandoff, config),
                booking_reference: None,
            },
            other => ToolResult {
                name: other.into(),
                ok: false,
                message: "That action is not available.".into(),
                booking_reference: None,
            },
        }
    }
}

impl Default for ToolExecutor {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn call(name: &str, args: serde_json::Value) -> ToolCall {
        ToolCall {
            name: name.into(),
            arguments: args,
        }
    }

    #[test]
    fn confirm_without_readback_is_refused() {
        let mut ex = ToolExecutor::new();
        let r = ex.execute(
            &ClinicConfig::demo(),
            &call("confirm_booking", serde_json::json!({})),
        );
        assert!(!r.ok);
    }

    #[test]
    fn propose_then_confirm_books() {
        let mut ex = ToolExecutor::new();
        let cfg = ClinicConfig::demo();
        let r = ex.execute(
            &cfg,
            &call(
                "propose_booking",
                serde_json::json!({"doctor_id":"dr-rao","date":"2026-12-15","slot":"10:00","patient_name":"Asha","phone_last4":"3210"}),
            ),
        );
        assert!(r.ok, "{}", r.message);
        assert!(r.message.contains("Shall I confirm"));
        let r = ex.execute(&cfg, &call("confirm_booking", serde_json::json!({})));
        assert!(r.ok);
        assert_eq!(r.booking_reference.as_deref(), Some("APT-0001"));
    }

    #[test]
    fn cancel_requires_identity() {
        let mut ex = ToolExecutor::new();
        let cfg = ClinicConfig::demo();
        ex.execute(
            &cfg,
            &call(
                "propose_booking",
                serde_json::json!({"doctor_id":"dr-rao","date":"2026-12-15","slot":"10:00","patient_name":"Asha","phone_last4":"3210"}),
            ),
        );
        ex.execute(&cfg, &call("confirm_booking", serde_json::json!({})));
        let bad = ex.execute(
            &cfg,
            &call(
                "cancel_booking",
                serde_json::json!({"reference":"APT-0001","phone_last4":"9999"}),
            ),
        );
        assert!(!bad.ok);
        let good = ex.execute(
            &cfg,
            &call(
                "cancel_booking",
                serde_json::json!({"reference":"APT-0001","phone_last4":"3210"}),
            ),
        );
        assert!(good.ok);
    }

    #[test]
    fn system_prompt_forbids_clinical_and_fees() {
        let p = system_prompt(&ClinicConfig::demo());
        assert!(p.contains("never diagnose"));
        assert!(p.contains("fee amount"));
        assert!(p.contains("dr-rao"));
    }
}
