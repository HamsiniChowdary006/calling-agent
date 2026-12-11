# Trial demo runbook (₹0: free credits, then pause)

Owner decision (2026-12-11): demo on real phone lines using trial
credits only, then pause — no paid plan is started.

## Golden rule: start trials LAST

Trial clocks are short (Exotel ~7 days; Plivo free credits time-boxed
to the first weeks). Every trial day spent debugging code is wasted.
Sequence:

1. **PR2–PR3 on fake PSTN** — full call path proven in CI (done for
   PR2's audio pipeline; PR3 adds provider adapters + fake driver).
2. **Browser-mic rehearsal** — golden-call scripts pass end-to-end in
   every Phase-1 language with local models.
3. **Sarvam account** (₹100 credits, no expiry pressure) — record a
   quality A/B: local models vs Sarvam on the same golden calls.
4. **Plivo India account + KYC** — GST/Udyam/CIN documents ready before
   signup; choose the India data region at signup (it cannot change).
   Rent one DID, point its answer URL at our webhook, enable audio
   streaming. Set `BudgetGuard` caps to the credit balance.
5. **Demo window (2–3 days)** — run the golden-call script from real
   phones on at least two carriers; capture latency, WER samples,
   barge-in behaviour, and cost per call from the ledger.
6. **Pause** — release the DID, rotate/suspend all trial keys, export
   transcripts + metrics, write the demo report. Nothing keeps billing.

## BudgetGuard settings for the trial

- `period_cap_paise` = trial credit value (e.g. ₹1,000 → 100000)
- `per_call_cap_paise` = 600 (₹6 — a 3-min Sarvam-path call estimates ~₹4.91)
- `per_call_max_minutes` = 5
- Provider consoles: set usage alerts at 50%/80% as a second line.

## Golden-call script (per language, minimum)

1. Greeting + language auto-detect (caller speaks Telugu → agent replies in Telugu)
2. Book an appointment (name, date, time slot-filling, confirmation readback)
3. Check status with a reference ID (digit handling, redaction in transcript)
4. Barge-in mid-sentence (bot stops <100ms, resumes correctly)
5. Silence / "hello?" recovery, wrong-language switch mid-call
6. "Connect me to a human" → transfer path
7. Code-mixed Hinglish/Tanglish utterance

## Demo report (produced at pause)

Per language: WER sample, first-audio latency p50/p95, task success,
handoff rate, cost per call vs the ZERO_BUDGET estimate, and the
go/no-go recommendation for a paid pilot.
