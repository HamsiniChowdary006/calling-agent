# Slice / PR plan (each PR: `make check` green, opened for your review)

- **PR1 foundation** (merged): workspace, `va-core` state machine/
  epochs/languages/intents/PII, `va-server` health, docs. No keys needed.
- **PR2 audio pipeline** (merged): μ-law codec, 8k↔16k resampling,
  20ms framing, energy VAD with hangover (Silero behind same trait in
  PR5), clause segmenter incl. Devanagari danda, fake-provider turn
  harness asserting the latency budget and barge-in epochs. No keys needed.
- **PR3 clinic domain** (merged, owner chose clinic/hospital
  2026-12-11): `va-clinic` booking engine (two-phase confirm,
  identity-checked reschedule/cancel, no double-booking), deterministic
  safety floor (emergency 112/108 override, clinical questions always
  escalate, no symptom data stored), fictional demo clinic config,
  golden-call script in eval/golden_calls/clinic.md.
- **PR4 telephony** (merged): `va-telephony` — Plivo Audio Streaming
  adapter (Answer XML, WS events, V3 HMAC signature) + Exotel
  Voicebot/AgentStream adapter (PCM16, Basic auth), normalized call
  events/commands, CDRs with masked numbers and cost estimates,
  BudgetGuard admission (zero budget refuses paid carriers politely),
  fake-PSTN driver running full golden clinic calls in CI, server
  webhook/WS routes with a live-verified Plivo stream test. Owner
  decision: real-phone demo on trial credits only, then pause —
  trials start last, per TRIAL_DEMO.md.
- **PR5 speech + dialog** (merged/open): `va-dialog` — provider traits
  (STT/TTS/LLM) with deterministic fakes for CI, local sidecar
  clients (IndicConformer/Parler served on localhost, PR7), Sarvam
  adapters behind `BudgetGuard` (STT per documented multipart API),
  OpenAI-compatible LLM client; dialog engine with safety floor
  before the LLM, config-driven clinic tools (readback enforced),
  guardrails blocking medical advice and invented fees; spoken
  digit/date/time normalization (en/hi/te/ta), script + code-mix
  language detection. Server WS loops run the engine with env-based
  provider selection — nothing is assumed configured. Golden
  booking/cancel/emergency flows pass through the fake-PSTN driver
  against the real engine.
- **PR6 storage + compliance** (this PR): `va-store` trait with
  in-memory + SQLite implementations (the seam for Postgres later;
  no Postgres claimed yet), transcripts redacted before persistence,
  recording consent gate, retention sweep, append-only audit log,
  bookings persisted per turn and restored at startup, token-gated
  admin API (disabled when no token configured).
- **PR7 training + eval** (this PR): `va-eval` (WER/CER, dataset
  manifest with commercial-license gate, golden-scenario runner —
  12 scenarios pass), `training/` (manifest-gated downloader, WER
  eval script, fine-tune dry-run/training script, speech sidecar
  implementing the PR5 contract with stub + transformers modes).
  No model was trained in this PR (no GPU/datasets yet); promotion
  rule: WER must improve on held-out clinic eval. Needs later: HF
  token + GPU host for real training.
- **PR8 admin UI + simulator**: dashboard (calls, transcripts, quality),
  browser-mic simulator, Playwright driver with screenshots.
- **PR9 ship**: Docker, CI (fmt/clippy/test/audit), load test, clean-clone
  RUNBOOK verification, HANDOVER.

Merging stays with the repo owner; each PR is opened with CI status and
test counts for review, same workflow as the email-blasting project.

- PR10 Trial readiness: BudgetGuard env caps + spend recording, Sarvam runtime selection, TRIAL_DEMO checklist + rehearsal evidence.
- PR11 Twilio adapter: Media Streams (TwiML Connect/Stream, μ-law, clear barge-in, HMAC-SHA1 webhook signature), college trial path without business KYC.
- PR12 College demo pack: walkthrough, viva Q&A, report outline; README/HANDOVER updated to PR12 state.
