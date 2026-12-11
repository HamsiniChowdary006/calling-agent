# Slice / PR plan (each PR: `make check` green, opened for your review)

- **PR1 foundation** (done locally): workspace, `va-core` state machine/
  epochs/languages/intents/PII, `va-server` health, docs. No keys needed.
- **PR2 audio pipeline**: μ-law/PCM codecs, resampling, Silero VAD,
  turn detection, barge-in clear, fake STT/TTS/LLM streaming harness,
  latency-budget tests. No keys needed.
- **PR3 telephony**: Plivo Audio Stream + Exotel Voicebot adapters,
  webhook signature verification, call lifecycle/CDR, fake-PSTN driver.
  At ₹0: fake-PSTN + browser simulator first; real DID only on trial
  credits or when the owner lifts the budget (see ZERO_BUDGET.md).
- **PR4 speech + dialog**: local-first speech (IndicConformer/IndicWhisper
  STT, Indic Parler-TTS/Piper TTS, local/Gemini-free LLM) with Sarvam as an
  optional paid adapter behind `BudgetGuard`; LLM tool calling, language
  detect + code-mix handling, slot-filling flows, guardrails.
  Needs at ₹0: nothing paid (HF account for gated model downloads).
- **PR5 storage + compliance**: Postgres/Redis/S3, transcripts, consented
  recording, retention, PII redaction, admin API, audit log.
- **PR6 training + eval**: dataset manifest/download, WER harness,
  fine-tune + ONNX export, golden-call suite per language. Needs: HF token.
- **PR7 admin UI + simulator**: dashboard (calls, transcripts, quality),
  browser-mic simulator, Playwright driver with screenshots.
- **PR8 ship**: Docker, CI (fmt/clippy/test/audit), load test, clean-clone
  RUNBOOK verification, HANDOVER.

Merging stays with the repo owner; each PR is opened with CI status and
test counts for review, same workflow as the email-blasting project.
