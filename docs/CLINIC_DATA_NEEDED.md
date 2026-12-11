# Clinic data needed (fill when a real clinic is onboarded)

The ₹0 trial demo uses the fictional Demo Care Clinic
(`config/clinic.demo.json`). The agent answers **only** from approved
clinic data in this file's shape — it never invents doctors, fees, or
timings. For a real clinic, provide:

## Clinic identity
- [ ] Clinic/hospital name (as callers should hear it)
- [ ] Address + landmark/parking notes for directions
- [ ] Timings per day, holidays, lunch break if phones close
- [ ] Languages to prioritize (Phase 1 supports 11)

## Departments & doctors
- [ ] Department list
- [ ] Per doctor: name, department, consulting days, slot times,
      slot length, max bookings per slot, leave handling
- [ ] Walk-in policy (can the agent offer walk-in, or appointments only?)

## Enquiry answers (approved wording)
- [ ] Fees policy: exact consultation fees per department, or
      "confirmed at reception" (agent never states an unapproved amount)
- [ ] Insurance/TPA accepted list (high level only)
- [ ] What to bring (reports, ID, previous prescriptions)
- [ ] Lab/pharmacy timings if different from clinic timings
- [ ] Report collection process (agent routes report *questions* to
      staff; it never interprets a report)

## Safety & handoff
- [ ] Staff handoff number(s) and hours (who answers, fallback order)
- [ ] Emergency protocol: nearest emergency department name/address
      the agent may state; confirm 112/108 wording for your state
- [ ] Callback policy: response time the agent may promise
- [ ] Recording: on/off, consent wording, retention period
- [ ] Data owner: who at the clinic approves config changes

## Booking rules
- [ ] How far ahead bookings open (e.g. 14 days)
- [ ] Same-day booking cutoff time
- [ ] Cancellation/reschedule cutoff (e.g. 2 hours before)
- [ ] Identity check for changes: booking reference + phone last-4
      (default in code) or clinic's own rule
- [ ] Reminder calls/messages: wanted later? (outbound = separate
      compliance scope, not in Phase 1)
