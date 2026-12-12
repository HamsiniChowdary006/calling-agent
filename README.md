# Inbound Voice Agent (Rust)

A production-grade **inbound** calling automation agent for India: a caller
dials a DID number, hears an AI assistant in their own language, and gets
their clinic task done (book/reschedule/cancel appointments, doctor
availability, timings, location, fees enquiries, human handoff) — with
barge-in, code-mixed speech handling, and full call records.

Built in Rust for low, flat latency under concurrency. Trained/evaluated
with public Indian-language speech datasets (see `docs/DATASETS.md`).

## Status

PR 1 (foundation), PR 2 (audio pipeline) and the clinic domain
(`va-clinic`: booking engine, safety guardrails, demo clinic config)
are implemented locally — 31 tests green: core call state machine,
barge-in epochs, 11-language model, generic intents/slots, PII helpers,
a zero-default spend guard (`BudgetGuard`), and a health-check server.
**Budget constraint: ₹0 to build and demo** — see `docs/ZERO_BUDGET.md`. See `docs/SLICES.md` for the full PR sequence
to an end product.

## Quick start

```sh
cargo test --workspace
cargo run -p va-server        # GET http://localhost:8080/health
```

No API keys are needed for PR 1. Keys needed for later slices are listed
in `docs/API_KEYS_NEEDED.md` — never commit them; use `.env` (see
`.env.example`) or your secret manager.

## Architecture (summary)

```
Caller -> DID (Plivo/Exotel India, Twilio trial) -> WebSocket media stream (8kHz)
       -> va-audio (resample, Silero VAD, turn detection)
       -> STT (Sarvam Saaras / local Indic model) -> language detect
       -> Dialog + LLM (tools) -> clause segmenter
       -> TTS (Sarvam Bulbul / local) -> 20ms frames -> caller
       -> Postgres (calls/transcripts) + S3 (consented recordings)
```

Full design: `docs/ARCHITECTURE.md`. Latency budget: first bot audio
< 1.2s after caller stops speaking; barge-in clear < 100ms.

## Languages (Phase 1)

English (Indian), Hindi, Telugu, Tamil, Kannada, Malayalam, Marathi,
Bengali, Gujarati, Punjabi, Odia. STT auto-detect covers a wider set;
unsupported detections fall back safely and offer a language choice.

## Compliance invariants

- Inbound only in Phase 1 (no outbound telemarketing series needed).
- AI identity disclosed in the greeting, in the caller's language.
- Recording off by default; only with the deployment's consent flow.
- Phone numbers masked in logs; long digit runs redacted in transcripts.
- Indian call media stays anchored in India (provider region pinning).


## Status

Slices PR1–PR12 are complete: foundation, audio, clinic domain,
telephony (Plivo/Exotel/Twilio), speech+dialog, storage+compliance,
training+eval, admin UI + simulator, ship hardening, trial
readiness, and the college demo pack. 93 tests green via
`make check`. This is a college project: the demo runs on the
browser simulator, with a Twilio US trial number as the real-phone
path (Indian DIDs need business KYC). See `docs/COLLEGE_DEMO.md`. See `HANDOVER.md`
for exactly what exists, what does not yet (trained models,
live carrier trial, GitHub CI permission), and owner actions.
