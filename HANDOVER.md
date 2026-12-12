# Handover

State of the clinic calling agent at PR9 (ship). Written to be
accurate about what exists and what does not.

## What exists (merged via PR1–PR9)

- **Rust workspace, 8 crates**: `va-core` (call state machine,
  barge-in epochs, BudgetGuard, secret-safe config), `va-audio`
  (μ-law, resampling, VAD, clause segmenter), `va-clinic` (booking
  engine, safety floor, scripts), `va-telephony` (Plivo V3 +
  Exotel adapters, CDR/budget admission, fake-PSTN driver),
  `va-dialog` (provider traits, dialog engine with guardrails,
  normalization, language detection), `va-store` (memory + SQLite,
  redaction, consent, retention, audit), `va-eval` (WER, dataset
  manifest gate, golden scenarios), `va-server` (Axum: webhooks,
  carrier WS, simulator WS, admin API, dashboard + simulator UI).
- **Safety properties, test-proven**: emergencies and clinical
  questions never reach the LLM; bookings require readback +
  confirmation; reschedule/cancel require reference + phone
  last-4; LLM medical advice and invented fees are filtered;
  transcripts are redacted before storage; recordings need consent;
  paid providers refuse at ₹0 budget.
- **Verification**: `make check` (secret scan + fmt + clippy +
  85 tests), 12 golden scenarios, Playwright UI driver (8/8),
  live WebSocket tests against the running server, load test tool.
- **Training pipeline**: license-gated dataset manifest/downloader,
  WER eval, fine-tune script (dry-run default), speech sidecar
  implementing the dialog contract.

## What does not exist yet (explicit)

- **No trained model.** Fine-tuning needs dataset downloads (HF
  account) and a GPU host. Local speech runs via the sidecar once
  models are downloaded; until then the agent rehearses with
  typed turns and deterministic fakes.
- **No live carrier call has been made.** Plivo/Exotel/Twilio
  adapters are implemented against provider documentation and
  verified over local WebSockets (Twilio webhook signature, TwiML,
  greeting media, and CDR persistence verified live locally in
  PR11). This is a college project without business KYC documents,
  so Indian DIDs are unavailable; the real-phone demo path is a
  Twilio US trial number (`docs/TRIAL_DEMO.md`, college path),
  gated on a trial account from the owner. Sarvam adapters are
  budget-gated and untested live.
- **GitHub CI is not running.** `.github/workflows/check.yml` is
  written but the Muse GitHub App lacks Workflows permission
  (403). Owner action: grant Workflows read/write to the app, or
  paste the file via GitHub's web editor. Until then `make check`
  is the gate.
- **Postgres/Redis/S3 are not implemented.** SQLite behind the
  `Store` trait is the current persistence; the trait is the swap
  seam when scale requires it.
- **Real clinic data is not loaded.** The trial uses the fictional
  Demo Care Clinic (`config/clinic.demo.json`); real data intake
  is specified in `docs/CLINIC_DATA_NEEDED.md`.

## Owner-only actions pending

1. GitHub repo settings: secret scanning + push protection,
   branch protection on `main`, visibility decision, Workflows
   permission for CI (above).
2. Trial accounts (Plivo/Exotel/Sarvam) when the demo window is
   chosen — start last, per `docs/TRIAL_DEMO.md`. Keys go in
   `.env`/secret manager, never in chat or the repo.
3. Hugging Face token for gated dataset/model downloads.
4. Real clinic data (when a real clinic is onboarded).

## Costs

- Build/demo: ₹0 (local models, fake PSTN, browser simulator).
- Trial demo: free credits only (Plivo/Exotel/Sarvam trials).
- Go-live estimate if budget lifts: ~₹815/month incl. GST at
  100 calls/month (Plivo DID + minutes, Sarvam speech/LLM),
  self-hosted. `BudgetGuard` caps must be raised deliberately.

## Where things live

- `docs/SLICES.md` — slice-by-slice record
- `docs/ARCHITECTURE.md`, `docs/DATASETS.md`, `docs/API_KEYS_NEEDED.md`
- `docs/ZERO_BUDGET.md`, `docs/TRIAL_DEMO.md`, `docs/CLINIC_DATA_NEEDED.md`
- `RUNBOOK.md` — operations; `SECURITY.md` — secret handling
- `eval/scenarios.json` — golden calls; `training/` — data + models
