# API keys & accounts needed (provide later, rotate freely)

**Zero-budget mode is the default** (see ZERO_BUDGET.md): PR1–PR2 and
the local-model path need no paid keys at all. Paid keys below are
only for trial demos / optional quality upgrades, always behind the
in-code `BudgetGuard` caps.

Do **not** paste keys in chat. Put them in `.env` locally / your secret
manager, or share through the secure vault when a slice needs them.
Use least-privilege, separate dev/prod keys; rotate after testing.

## Needed for PR3 (telephony) — pick primary

- **Plivo** (recommended primary): Auth ID + Auth Token, one Indian DID
  number. Business KYC required (GST/Udyam/CIN). India media anchoring
  must be enabled. Published India voice ~₹0.38/min, number ~₹200/mo.
- **Exotel** (secondary): Account SID + API key, virtual number,
  Voicebot/streaming enabled on the plan.
- Twilio only for non-India/dev testing (no Indian local numbers).

## Needed for PR4 (speech + LLM)

- **Sarvam AI**: one API key (Saaras STT + Bulbul TTS + Sarvam LLM).
- **LLM primary** (choose one): OpenAI API key **or** Google Gemini
  API key **or** Sarvam-only. One fallback key is enough.
- Optional for comparison: Deepgram (English STT), ElevenLabs (TTS).

## Needed for PR5–PR6 (storage + training)

- Postgres + Redis + S3-compatible bucket (or local Docker for dev).
- **Hugging Face token** (read) — IndicVoices/Kathbath are gated-auto:
  accept each dataset's terms on your HF account first.
- A GPU machine/Colab-class instance only if you want the fine-tune
  run executed; eval runs on CPU for small subsets.

## Needed for go-live

- India-region host (VM/container) with a public HTTPS/WSS domain.
- Business KYC documents for the telephony provider.
- Human handoff number(s) / SIP endpoint for transfers.
