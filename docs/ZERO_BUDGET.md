# Zero-budget plan (owner constraint: ₹0)

The build is ₹0. A real public phone number is the only part that can
never be sustainably ₹0 — carriers charge for numbers/minutes — so the
plan separates "build & demo" (₹0) from "go live" (small, capped).

## ₹0 build & demo stack (default)

| Layer | Zero-cost choice | Notes |
|---|---|---|
| Code, CI | Rust, GitHub public repo | ₹0 |
| Datasets | HF IndicVoices/Kathbath/Common Voice/FLEURS | ₹0; accept gated terms |
| STT | Local IndicConformer (MIT, 22 langs) / IndicWhisper (MIT) | CPU/GPU you already own; utterance-level, no documented streaming |
| TTS | Local Indic Parler-TTS (Apache-2.0, 21 langs) / Piper | Slower than API TTS; sentence-level |
| LLM | Local Ollama (small Gemma/Qwen) or Gemini free tier | Gemini free tier: no card, rate-limited, prompts may be used to improve Google's products — never send caller PII there |
| Storage | Local Docker Postgres/Redis, local disk | ₹0 |
| Demo transport | Browser-mic simulator + fake-PSTN driver | Full dialog, barge-in, transcripts — no phone number |
| Fine-tuning | Kaggle/Colab free GPU quotas, LoRA on subsets | Full fine-tune may exceed free quotas; eval runs anywhere |
| Hosting (demo) | Your own machine + tunnel for webhooks | Fine for demos; not production uptime |

## ₹0 real-phone demo (trials, time-boxed)

- Plivo India: published ₹1,000 free credits on the India pricing page
  (verify in console; credits time-boxed). Exotel: 7-day trial, ₹500 credits.
- Sarvam: ₹100 free credits for new users ≈ 25 short test calls mixed
  STT+TTS+LLM. Use for quality comparison, not as the default path.
- Indian DID rental still needs business KYC even on trials.

## Go-live minimum (when/if you choose to spend)

Published pre-GST rates used by `BudgetGuard::estimate_call_paise`:
Plivo DID ₹200/month + ₹0.38/min inbound (30s pulse); Sarvam STT
₹0.49/min; Bulbul v4 Flash ₹2.00/1,000 chars; LLM ~₹0.30/call estimate.
Assumes a 3-minute call, ~1,000 bot-spoken characters.

| Calls/month | Telephony | STT | TTS | LLM~ | Total~ | With 18% GST~ |
|---|---|---|---|---|---|---|
| 100 | ₹314 | ₹147 | ₹200 | ₹30 | ₹691 | ₹815 |
| 500 | ₹770 | ₹735 | ₹1,000 | ₹150 | ₹2,655 | ₹3,133 |
| 1,000 | ₹1,340 | ₹1,470 | ₹2,000 | ₹300 | ₹5,110 | ₹6,030 |

Plus hosting if not self-hosted (small India VM, few hundred ₹/month —
confirm current provider pricing). Self-hosted STT/TTS/LLM removes the
STT/TTS/LLM columns, leaving telephony + hosting only.

## Spend guardrails (in code, PR1 amendment)

- `BudgetGuard` defaults to ₹0: every paid provider step is refused
  until the owner sets explicit period + per-call caps.
- Per-call minute cap (default 5) and per-call paise cap cut runaway calls.
- Cost estimator uses the published rates above; the admin UI (PR7)
  will show spend per call/day against the cap.
- Provider accounts: set hard usage caps/alerts in each console too —
  code guardrails are the second line, not the only one.
