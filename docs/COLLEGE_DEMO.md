# College demo pack

This project is a college build: no business KYC documents, zero
budget. The demo therefore runs on the browser simulator (primary)
with an optional real-phone call via a Twilio US trial number
(PR11, see TRIAL_DEMO.md "College path"). Indian DIDs are out of
scope for the demo because Plivo/Exotel require GST/CIN/Udyam KYC.

## 10-minute demo walkthrough

Setup (before the audience arrives):

```bash
make check                       # 93 tests, secret scan, clippy
PORT=8080 STORE_PATH=./data/va.db ADMIN_TOKEN=<token> cargo run -p va-server
# open http://localhost:8080/simulator and http://localhost:8080/
```

1. **Problem + architecture (2 min).** Clinic front desks miss calls;
   the agent answers in 11 Indian languages, books appointments, and
   refuses everything clinical. Show the crate map in README:
   audio → dialog → clinic → store, telephony adapters at the edge.
2. **Live booking (3 min).** Simulator, English: "I want an
   appointment with Dr Rao tomorrow at ten, my name is Asha, phone
   98765 43210." Point out slot offering, readback before confirm,
   booking reference, then the same booking appearing in the
   dashboard. Repeat one turn in Hindi or Telugu to show language
   stickiness.
3. **Safety floor (2 min).** "I have chest pain" → emergency script
   (112/108), no booking. "What medicine should I take?" → refusal +
   staff handoff. Explain: deterministic rules run *before* the LLM,
   so no prompt can talk the agent into medical advice; a test
   proves the LLM is never called on these paths.
4. **Engineering evidence (2 min).** `make check` output (93 tests),
   golden scenarios 12/12 (`eval/scenarios.json`), Playwright driver
   8/8, load test 20/20 concurrent bookings — and the two real bugs
   the load test caught (shared-schedule race, ISO-date parsing).
5. **Honest limits (1 min).** No trained model yet (pretrained Indic
   models + license-gated dataset pipeline), no Indian number
   without business KYC, Twilio trial path built for a real call,
   CI blocked on a GitHub App permission. HANDOVER.md lists these.

## Viva questions this build can answer

- *Why Rust?* Predictable latency for real-time audio, no GC pauses,
  strong typing for the call state machine (illegal transitions are
  rejected, tested).
- *How does barge-in work?* VAD detects caller speech during bot
  playback; the server sends the carrier a clear/flush command and
  bumps an epoch counter so stale TTS frames are dropped.
- *How do you stop double-booking?* One shared schedule behind a
  mutex; tool execution locks per call; concurrent-engine regression
  test + 20-session load test.
- *What stops the LLM inventing fees or medical advice?* Fees come
  verbatim from clinic config; a guardrail filter replaces LLM text
  containing fee amounts or medical-advice patterns; safety floor
  bypasses the LLM entirely for emergency/clinical intents.
- *Privacy?* Transcripts redacted before storage (digit runs
  masked), recordings only with consent, retention sweep, masked
  numbers in CDRs/dashboard, secrets never in git (scanner in
  `make check`, negative-tested).
- *Cost control?* BudgetGuard caps default to ₹0; paid providers
  refuse until caps are set; spend records per call and depletes
  the period cap.
- *Datasets/training?* License-gated manifest: only verified
  permissive licenses can be downloaded for commercial use;
  WER/CER harness + golden scenarios evaluate any model swap;
  fine-tuning is dry-run by default and promotion requires WER
  improvement on held-out clinic eval.

## Report outline

1. Introduction — problem, scope (appointments + approved enquiries
   only), constraints (zero budget, college demo).
2. Literature/datasets — Indic speech datasets, license analysis
   (docs/DATASETS.md), pretrained model choices.
3. System design — architecture diagram, crate responsibilities,
   call state machine, safety-floor design.
4. Implementation — audio pipeline, dialog engine + tools,
   telephony adapters (Plivo/Exotel/Twilio), storage/compliance,
   admin UI + simulator.
5. Evaluation — 93 tests, 12 golden scenarios, driver, load test,
   latency numbers, bugs found by testing.
6. Limitations & future work — HANDOVER.md (trained models, Indian
   DID KYC, CI, Postgres).
7. Conclusion.

## Screenshots to capture

- Simulator mid-booking (readback + reference) — driver produces
  these under `tools/driver/screenshots/`.
- Dashboard with calls/bookings/audit populated.
- `make check` green output; load-test summary line.
