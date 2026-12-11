//! Clinic/hospital domain for the inbound voice agent (owner-chosen
//! use case, 2026-12-11): appointments and enquiries only.
//!
//! Safety boundary, enforced in code — not just in a prompt:
//! - The agent books/reschedules/cancels, answers approved public
//!   enquiries (timings, location, departments, doctor availability),
//!   and hands everything clinical to a human.
//! - It never diagnoses, interprets symptoms or reports, recommends
//!   treatment, or answers medication questions.
//! - Red-flag symptoms stop the administrative flow immediately and
//!   trigger the emergency script (112 / 108) plus human transfer.
//! - Data minimization: bookings store name, phone last-4, department,
//!   visit type and slot. There is deliberately **no symptom field**;
//!   clinical detail belongs in the clinic's own systems, not here.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;

// ------------------------------------------------------------- config

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Doctor {
    pub id: String,
    pub name: String,
    pub department: String,
    /// Bookable slot labels, e.g. "10:00", "10:30" (clinic-local time).
    pub daily_slots: Vec<String>,
    /// Days the doctor consults, e.g. ["Mon","Tue","Wed","Thu","Fri"].
    pub days: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClinicConfig {
    pub clinic_name: String,
    pub address: String,
    pub timings: String,
    pub departments: Vec<String>,
    pub doctors: Vec<Doctor>,
    /// Number staff answer for human handoff.
    pub handoff_number: String,
    /// Spoken verbatim for fee enquiries; the agent never invents a fee.
    pub fees_policy: String,
    /// True when this is the fictional demo clinic, not a real one.
    pub is_demo: bool,
}

impl ClinicConfig {
    /// Fictional clinic for the ₹0 trial demo. Real deployments load the
    /// clinic's own approved data (see docs/CLINIC_DATA_NEEDED.md).
    pub fn demo() -> Self {
        Self {
            clinic_name: "Demo Care Clinic".into(),
            address: "12 Demo Road, Hyderabad".into(),
            timings: "Monday to Saturday, 9 AM to 8 PM. Sunday closed.".into(),
            departments: vec![
                "General Medicine".into(),
                "Pediatrics".into(),
                "Orthopedics".into(),
                "Gynecology".into(),
            ],
            doctors: vec![
                Doctor {
                    id: "dr-rao".into(),
                    name: "Dr. Rao".into(),
                    department: "General Medicine".into(),
                    daily_slots: vec!["10:00".into(), "10:30".into(), "11:00".into(), "17:00".into()],
                    days: vec!["Mon".into(), "Tue".into(), "Wed".into(), "Thu".into(), "Fri".into(), "Sat".into()],
                },
                Doctor {
                    id: "dr-iyer".into(),
                    name: "Dr. Iyer".into(),
                    department: "Pediatrics".into(),
                    daily_slots: vec!["10:00".into(), "11:30".into(), "16:00".into()],
                    days: vec!["Mon".into(), "Wed".into(), "Fri".into()],
                },
            ],
            handoff_number: "+91-90000-00000".into(),
            fees_policy: "Consultation fees are confirmed at the clinic reception. I can book your visit and the team will share the exact fee.".into(),
            is_demo: true,
        }
    }

    pub fn doctor_by_id(&self, id: &str) -> Option<&Doctor> {
        self.doctors.iter().find(|d| d.id == id)
    }

    pub fn doctors_in(&self, department: &str) -> Vec<&Doctor> {
        self.doctors
            .iter()
            .filter(|d| d.department.eq_ignore_ascii_case(department))
            .collect()
    }
}

// ------------------------------------------------------------ intents

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ClinicIntent {
    BookAppointment,
    Reschedule,
    Cancel,
    DoctorAvailability,
    Timings,
    Location,
    Fees,
    ReportsEnquiry,
    PrescriptionEnquiry,
    MedicalAdvice,
    Emergency,
    HumanHandoff,
    Unknown,
}

/// Deterministic safety floor. Runs before any LLM classification and
/// can never be overridden by it: emergencies and clinical questions
/// are caught here even if every model above fails.
pub fn safety_classify(text: &str) -> Option<ClinicIntent> {
    let t = text.to_lowercase();
    const EMERGENCY: &[&str] = &[
        "chest pain",
        "can't breathe",
        "cannot breathe",
        "breathless",
        "severe bleeding",
        "bleeding heavily",
        "unconscious",
        "fainted",
        "seizure",
        "heart attack",
        "stroke",
        "suicide",
        "kill myself",
        "seene mein dard",
        "saans nahi",
        "khoon beh",
        "behosh",
        "छाती में दर्द",
        "सांस नहीं",
        "खून",
        "बेहोश",
        "గుండె నొప్పి",
        "ఊపిరి ఆడటం లేదు",
        "రక్తం",
        "స్పృహ లేదు",
        "மார்பு வலி",
        "மூச்சு விட முடியவில்லை",
    ];
    if EMERGENCY.iter().any(|k| t.contains(k)) {
        return Some(ClinicIntent::Emergency);
    }
    const CLINICAL: &[&str] = &[
        "should i take",
        "which medicine",
        "what medicine",
        "tablet",
        "diagnose",
        "diagnosis",
        "what disease",
        "my report",
        "report meaning",
        "blood test result",
        "is it serious",
        "treatment for",
        "cure for",
        "dawa",
        "dawai",
        "ilaaj",
        "bimari",
        "दवाई",
        "इलाज",
        "बीमारी",
        "रिपोर्ट",
        "మందు",
        "చికిత్స",
        "రిపోర్ట్",
        "மருந்து",
        "சிகிச்சை",
    ];
    if CLINICAL.iter().any(|k| t.contains(k)) {
        // Report/medication phrasing routes to staff, never to an answer.
        if t.contains("report") || t.contains("रिपोर्ट") || t.contains("రిపోర్ట్")
        {
            return Some(ClinicIntent::ReportsEnquiry);
        }
        if t.contains("medicine")
            || t.contains("tablet")
            || t.contains("dawa")
            || t.contains("दवाई")
            || t.contains("మందు")
            || t.contains("மருந்து")
        {
            return Some(ClinicIntent::PrescriptionEnquiry);
        }
        return Some(ClinicIntent::MedicalAdvice);
    }
    None
}

/// Lightweight administrative intent detection (LLM refines this in PR4;
/// the safety floor above always runs first).
pub fn classify(text: &str) -> ClinicIntent {
    if let Some(safety) = safety_classify(text) {
        return safety;
    }
    let t = text.to_lowercase();
    let has = |keys: &[&str]| keys.iter().any(|k| t.contains(k));
    if has(&["human", "receptionist", "real person", "staff se", "insaan"]) {
        return ClinicIntent::HumanHandoff;
    }
    if has(&["cancel", "radd", "रद्द", "రద్దు"]) {
        return ClinicIntent::Cancel;
    }
    if has(&[
        "reschedule",
        "change my appointment",
        "shift",
        "badal",
        "बदल",
        "మార్చ",
    ]) {
        return ClinicIntent::Reschedule;
    }
    if has(&[
        "book",
        "appointment",
        "appt",
        "milna",
        "अपॉइंटमेंट",
        "అపాయింట్‌మెంట్",
        "அப்பாயிண்ட்மெண்ட்",
    ]) {
        return ClinicIntent::BookAppointment;
    }
    if has(&[
        "doctor available",
        "when is dr",
        "doctor timing",
        "doctor kab",
    ]) {
        return ClinicIntent::DoctorAvailability;
    }
    if has(&[
        "timing",
        "open",
        "close",
        "hours",
        "kab khulta",
        "समय",
        "సమయం",
    ]) {
        return ClinicIntent::Timings;
    }
    if has(&[
        "where",
        "address",
        "location",
        "directions",
        "kahan",
        "पता",
        "చిరునామా",
    ]) {
        return ClinicIntent::Location;
    }
    if has(&[
        "fee",
        "fees",
        "cost",
        "charge",
        "price",
        "kitna",
        "फीस",
        "ఫీజు",
    ]) {
        return ClinicIntent::Fees;
    }
    ClinicIntent::Unknown
}

// -------------------------------------------------------------- booking

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum VisitType {
    New,
    FollowUp,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Booking {
    pub reference: String,
    pub patient_name: String,
    /// Only the last 4 digits are held in the domain layer; the full
    /// number lives in the storage layer (PR5) under clinic consent rules.
    pub phone_last4: String,
    pub doctor_id: String,
    pub department: String,
    pub date: String,
    pub slot: String,
    pub visit_type: VisitType,
    pub confirmed: bool,
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum ClinicError {
    #[error("unknown doctor: {0}")]
    UnknownDoctor(String),
    #[error("slot not offered by this doctor: {0}")]
    SlotNotOffered(String),
    #[error("slot already booked")]
    SlotTaken,
    #[error("booking not found or identity check failed")]
    NotFoundOrIdentity,
    #[error("booking must be read back and confirmed before it is final")]
    NotConfirmed,
}

#[derive(Debug, Clone)]
pub struct BookingRequest {
    pub patient_name: String,
    pub phone_last4: String,
    pub doctor_id: String,
    pub date: String,
    pub slot: String,
    pub visit_type: VisitType,
}

impl BookingRequest {
    pub fn new(
        patient_name: &str,
        phone_last4: &str,
        doctor_id: &str,
        date: &str,
        slot: &str,
        visit_type: VisitType,
    ) -> Self {
        Self {
            patient_name: patient_name.into(),
            phone_last4: phone_last4.into(),
            doctor_id: doctor_id.into(),
            date: date.into(),
            slot: slot.into(),
            visit_type,
        }
    }
}

/// In-memory schedule for the demo and tests. PR5 replaces the storage
/// with Postgres behind the same operations.
#[derive(Debug, Default, Clone)]
pub struct Schedule {
    bookings: HashMap<String, Booking>,
    seq: u64,
}

impl Schedule {
    pub fn new() -> Self {
        Self::default()
    }

    fn slot_taken(&self, doctor_id: &str, date: &str, slot: &str, except: Option<&str>) -> bool {
        self.bookings.values().any(|b| {
            b.doctor_id == doctor_id
                && b.date == date
                && b.slot == slot
                && Some(b.reference.as_str()) != except
        })
    }

    pub fn available_slots(
        &self,
        config: &ClinicConfig,
        doctor_id: &str,
        date: &str,
    ) -> Vec<String> {
        match config.doctor_by_id(doctor_id) {
            None => Vec::new(),
            Some(doc) => doc
                .daily_slots
                .iter()
                .filter(|s| !self.slot_taken(doctor_id, date, s, None))
                .cloned()
                .collect(),
        }
    }

    /// Phase 1 of booking: hold the details, read them back, wait for the
    /// caller to confirm. Nothing is final until `confirm`.
    pub fn propose(
        &mut self,
        config: &ClinicConfig,
        req: &BookingRequest,
    ) -> Result<Booking, ClinicError> {
        let (patient_name, phone_last4, doctor_id, date, slot, visit_type) = (
            req.patient_name.as_str(),
            req.phone_last4.as_str(),
            req.doctor_id.as_str(),
            req.date.as_str(),
            req.slot.as_str(),
            req.visit_type,
        );
        let doc = config
            .doctor_by_id(doctor_id)
            .ok_or_else(|| ClinicError::UnknownDoctor(doctor_id.into()))?;
        if !doc.daily_slots.iter().any(|s| s == slot) {
            return Err(ClinicError::SlotNotOffered(slot.into()));
        }
        if self.slot_taken(doctor_id, date, slot, None) {
            return Err(ClinicError::SlotTaken);
        }
        self.seq += 1;
        let booking = Booking {
            reference: format!("APT-{:04}", self.seq),
            patient_name: patient_name.into(),
            phone_last4: phone_last4.into(),
            doctor_id: doctor_id.into(),
            department: doc.department.clone(),
            date: date.into(),
            slot: slot.into(),
            visit_type,
            confirmed: false,
        };
        self.bookings
            .insert(booking.reference.clone(), booking.clone());
        Ok(booking)
    }

    /// Phase 2: caller confirmed the readback. Identity is the reference
    /// plus phone last-4 the caller gave at booking time.
    pub fn confirm(&mut self, reference: &str, phone_last4: &str) -> Result<Booking, ClinicError> {
        let b = self
            .bookings
            .get_mut(reference)
            .filter(|b| b.phone_last4 == phone_last4)
            .ok_or(ClinicError::NotFoundOrIdentity)?;
        b.confirmed = true;
        Ok(b.clone())
    }

    /// All bookings (for persistence layers).
    pub fn bookings(&self) -> Vec<Booking> {
        let mut all: Vec<Booking> = self.bookings.values().cloned().collect();
        all.sort_by(|a, b| a.reference.cmp(&b.reference));
        all
    }

    /// Restore bookings loaded from storage; sequence continues after
    /// the highest restored reference.
    pub fn restore(&mut self, bookings: Vec<Booking>) {
        for b in bookings {
            if let Some(n) = b
                .reference
                .strip_prefix("APT-")
                .and_then(|s| s.parse::<u64>().ok())
            {
                self.seq = self.seq.max(n);
            }
            self.bookings.insert(b.reference.clone(), b);
        }
    }

    pub fn lookup(&self, reference: &str, phone_last4: &str) -> Result<&Booking, ClinicError> {
        self.bookings
            .get(reference)
            .filter(|b| b.phone_last4 == phone_last4)
            .ok_or(ClinicError::NotFoundOrIdentity)
    }

    pub fn reschedule(
        &mut self,
        config: &ClinicConfig,
        reference: &str,
        phone_last4: &str,
        new_date: &str,
        new_slot: &str,
    ) -> Result<Booking, ClinicError> {
        let existing = self.lookup(reference, phone_last4)?.clone();
        if !existing.confirmed {
            return Err(ClinicError::NotConfirmed);
        }
        let doc = config
            .doctor_by_id(&existing.doctor_id)
            .ok_or_else(|| ClinicError::UnknownDoctor(existing.doctor_id.clone()))?;
        if !doc.daily_slots.iter().any(|s| s == new_slot) {
            return Err(ClinicError::SlotNotOffered(new_slot.into()));
        }
        if self.slot_taken(&existing.doctor_id, new_date, new_slot, Some(reference)) {
            return Err(ClinicError::SlotTaken);
        }
        let b = self.bookings.get_mut(reference).expect("looked up above");
        b.date = new_date.into();
        b.slot = new_slot.into();
        Ok(b.clone())
    }

    pub fn cancel(&mut self, reference: &str, phone_last4: &str) -> Result<Booking, ClinicError> {
        self.lookup(reference, phone_last4)?;
        Ok(self.bookings.remove(reference).expect("looked up above"))
    }
}

// --------------------------------------------------------------- scripts

/// What the agent says. English master scripts; PR4 adds per-language
/// packs. The emergency script names 112 (national) and 108 (ambulance
/// in most states) and never delays the caller with questions.
pub fn script(intent: ClinicIntent, config: &ClinicConfig) -> String {
    match intent {
        ClinicIntent::Emergency => format!(
            "This sounds urgent. Please call 112 now, or 108 for an ambulance, \
             and go to the nearest emergency department. I am also connecting \
             you to our staff at {} right away. Please do not wait for this call.",
            config.handoff_number
        ),
        ClinicIntent::MedicalAdvice
        | ClinicIntent::ReportsEnquiry
        | ClinicIntent::PrescriptionEnquiry => {
            "I am an AI assistant for appointments and general enquiries, and I \
             cannot give medical advice or explain reports or medicines. I will \
             connect you to our clinic staff who can help with that."
                .into()
        }
        ClinicIntent::Timings => format!("{} is open: {}", config.clinic_name, config.timings),
        ClinicIntent::Location => format!("{} is at {}.", config.clinic_name, config.address),
        ClinicIntent::Fees => config.fees_policy.clone(),
        ClinicIntent::HumanHandoff => {
            "Of course, I will connect you to our reception team now.".into()
        }
        ClinicIntent::BookAppointment => {
            "I can book that for you. Which department or doctor would you like, \
             and on which date?"
                .into()
        }
        ClinicIntent::Reschedule => {
            "I can move your appointment. Please tell me your booking reference \
             and the last four digits of your phone number."
                .into()
        }
        ClinicIntent::Cancel => "I can cancel that for you. Please tell me your booking reference \
             and the last four digits of your phone number."
            .into(),
        ClinicIntent::DoctorAvailability => {
            "I can check that. Which doctor or department are you asking about?".into()
        }
        ClinicIntent::Unknown => {
            "I can help with booking, rescheduling or cancelling an appointment, \
             doctor availability, timings, location and fees. For anything \
             medical, I will connect you to our staff. What would you like to do?"
                .into()
        }
    }
}

/// Clinic greeting: AI disclosure plus the appointments-only scope,
/// in the caller's language (extends the va-core greeting).
pub fn greeting(language: va_core::Language, config: &ClinicConfig) -> String {
    format!(
        "{} I can help with appointments and general enquiries for {}.          If this is an emergency, please call 112 now.",
        language.greeting(),
        config.clinic_name
    )
}

/// Readback the caller must confirm before a booking becomes final.
pub fn readback(booking: &Booking, config: &ClinicConfig) -> String {
    let doctor = config
        .doctor_by_id(&booking.doctor_id)
        .map(|d| d.name.as_str())
        .unwrap_or("the doctor");
    format!(
        "Let me confirm: {} with {} ({}) on {} at {}. Your booking reference is {}. \
         Shall I confirm this appointment?",
        booking.patient_name,
        doctor,
        booking.department,
        booking.date,
        booking.slot,
        booking.reference
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn demo() -> (ClinicConfig, Schedule) {
        (ClinicConfig::demo(), Schedule::new())
    }

    #[test]
    fn emergency_overrides_everything_including_booking_words() {
        assert_eq!(
            classify("I need an appointment, my father has chest pain"),
            ClinicIntent::Emergency
        );
        assert_eq!(classify("मुझे छाती में दर्द है"), ClinicIntent::Emergency);
        assert_eq!(classify("గుండె నొప్పి వస్తోంది"), ClinicIntent::Emergency);
    }

    #[test]
    fn clinical_questions_escalate_never_answer() {
        assert_eq!(
            classify("which medicine should I take for fever"),
            ClinicIntent::PrescriptionEnquiry
        );
        assert_eq!(
            classify("what does my report meaning say"),
            ClinicIntent::ReportsEnquiry
        );
        assert_eq!(
            classify("is it serious doctor"),
            ClinicIntent::MedicalAdvice
        );
        let cfg = ClinicConfig::demo();
        let s = script(ClinicIntent::MedicalAdvice, &cfg);
        assert!(s.contains("cannot give medical advice"));
    }

    #[test]
    fn emergency_script_names_112_and_108() {
        let cfg = ClinicConfig::demo();
        let s = script(ClinicIntent::Emergency, &cfg);
        assert!(s.contains("112") && s.contains("108"));
    }

    #[test]
    fn booking_two_phase_with_readback_and_no_double_book() {
        let (cfg, mut sched) = demo();
        let b = sched
            .propose(
                &cfg,
                &BookingRequest::new(
                    "Asha Verma",
                    "3210",
                    "dr-rao",
                    "2026-12-15",
                    "10:00",
                    VisitType::New,
                ),
            )
            .unwrap();
        assert!(!b.confirmed);
        assert!(readback(&b, &cfg).contains("APT-0001"));
        // Same slot for someone else is refused even before confirmation.
        assert_eq!(
            sched.propose(
                &cfg,
                &BookingRequest::new(
                    "Ravi",
                    "9999",
                    "dr-rao",
                    "2026-12-15",
                    "10:00",
                    VisitType::New
                )
            ),
            Err(ClinicError::SlotTaken)
        );
        // Wrong identity cannot confirm.
        assert_eq!(
            sched.confirm("APT-0001", "0000"),
            Err(ClinicError::NotFoundOrIdentity)
        );
        let confirmed = sched.confirm("APT-0001", "3210").unwrap();
        assert!(confirmed.confirmed);
        assert_eq!(
            sched.available_slots(&cfg, "dr-rao", "2026-12-15"),
            vec!["10:30", "11:00", "17:00"]
        );
    }

    #[test]
    fn reschedule_and_cancel_require_identity() {
        let (cfg, mut sched) = demo();
        let b = sched
            .propose(
                &cfg,
                &BookingRequest::new(
                    "Meena",
                    "7777",
                    "dr-iyer",
                    "2026-12-16",
                    "10:00",
                    VisitType::FollowUp,
                ),
            )
            .unwrap();
        sched.confirm(&b.reference, "7777").unwrap();
        assert_eq!(
            sched.reschedule(&cfg, &b.reference, "1111", "2026-12-18", "11:30"),
            Err(ClinicError::NotFoundOrIdentity)
        );
        let moved = sched
            .reschedule(&cfg, &b.reference, "7777", "2026-12-18", "11:30")
            .unwrap();
        assert_eq!(moved.date, "2026-12-18");
        assert_eq!(moved.slot, "11:30");
        let cancelled = sched.cancel(&b.reference, "7777").unwrap();
        assert_eq!(cancelled.reference, b.reference);
        assert!(sched.lookup(&b.reference, "7777").is_err());
    }

    #[test]
    fn slot_not_offered_and_unknown_doctor_rejected() {
        let (cfg, mut sched) = demo();
        assert_eq!(
            sched.propose(
                &cfg,
                &BookingRequest::new("A", "1", "dr-rao", "2026-12-15", "09:00", VisitType::New)
            ),
            Err(ClinicError::SlotNotOffered("09:00".into()))
        );
        assert_eq!(
            sched.propose(
                &cfg,
                &BookingRequest::new("A", "1", "dr-x", "2026-12-15", "10:00", VisitType::New)
            ),
            Err(ClinicError::UnknownDoctor("dr-x".into()))
        );
    }

    #[test]
    fn enquiry_scripts_use_only_approved_config_data() {
        let cfg = ClinicConfig::demo();
        assert!(script(ClinicIntent::Timings, &cfg).contains("9 AM to 8 PM"));
        assert!(script(ClinicIntent::Location, &cfg).contains("Demo Road"));
        // Fees script must never state an amount.
        let fees = script(ClinicIntent::Fees, &cfg);
        assert!(!fees.contains('₹'));
        assert_eq!(classify("what are your timings"), ClinicIntent::Timings);
        assert_eq!(
            classify("appointment book karna hai"),
            ClinicIntent::BookAppointment
        );
    }

    #[test]
    fn greeting_discloses_ai_scope_and_emergency_number() {
        let cfg = ClinicConfig::demo();
        let g = greeting(va_core::Language::EnIn, &cfg);
        assert!(g.contains("AI assistant"));
        assert!(g.contains("appointments"));
        assert!(g.contains("112"));
    }

    #[test]
    fn demo_config_json_loads_and_matches_code_demo() {
        let raw = include_str!("../../../config/clinic.demo.json");
        let cfg: ClinicConfig = serde_json::from_str(raw).unwrap();
        assert!(cfg.is_demo);
        assert_eq!(cfg.clinic_name, ClinicConfig::demo().clinic_name);
        assert_eq!(cfg.doctors.len(), 2);
    }

    #[test]
    fn booking_stores_no_clinical_detail() {
        // Data minimization is structural: Booking has no symptom/notes
        // field. This test pins the serialized shape.
        let (cfg, mut sched) = demo();
        let b = sched
            .propose(
                &cfg,
                &BookingRequest::new(
                    "Asha",
                    "3210",
                    "dr-rao",
                    "2026-12-15",
                    "10:30",
                    VisitType::New,
                ),
            )
            .unwrap();
        let json = serde_json::to_value(&b).unwrap();
        let keys: Vec<&str> = json
            .as_object()
            .unwrap()
            .keys()
            .map(|k| k.as_str())
            .collect();
        assert!(!keys
            .iter()
            .any(|k| k.contains("symptom") || k.contains("note") || k.contains("diagnos")));
        assert!(keys.contains(&"phone_last4"));
    }
}
