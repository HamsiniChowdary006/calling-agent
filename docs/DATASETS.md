# Datasets & training plan

## Honest scope

Training a foundation STT/TTS model from zero needs GPU-weeks and far
more data than any public Indic corpus provides. The product path is:
**pretrained Indic models + public-dataset evaluation + domain
fine-tuning** (names, numbers, code-mix, telephony 8kHz noise). The
`training/` pipelines make that reproducible; Rust does inference only.

## Primary datasets (Hugging Face, license-checked)

| Dataset | Use | Languages | License note |
|---|---|---|---|
| ai4bharat/IndicVoices | STT eval + fine-tune (spontaneous speech) | 22 scheduled | CC BY 4.0; HF gated-auto (accept terms) |
| ai4bharat/Kathbath | STT eval + fine-tune (read speech, 1,684h) | 12 | CC0 packaging; HF gated-auto |
| ai4bharat/Shrutilipi | STT eval (broadcast/news register) | 12 | CC BY 4.0 |
| IndicSUPERB | Benchmark tasks (ASR/LID/etc.) | 12 | Benchmark over Kathbath |
| Mozilla Common Voice | English + Indic STT eval | many | CC0 |
| google/fleurs | Multilingual STT/TTS eval | 102 incl. Indic | CC BY 4.0 |
| MUCS / code-mix corpora | Hinglish/code-mix robustness | hi-en etc. | Check per-corpus |
| MASSIVE | Intent/slot eval (incl. Hindi) | 51 | CC BY 4.0 |
| AI4Bharat IndicTTS data | TTS eval/fine-tune reference | 13 | Check per-release |

Kaggle sets are used **only** when the manifest records a verified
commercial-use license; unclear-license sets are excluded by default.

## Pipelines (PR6)

1. `training/download.py` — pinned revisions, checksum manifest.
2. `training/prepare.py` — 16kHz mono, text normalization (numbers
   spoken out, native script + romanized variants), 8kHz telephony
   augmentation (μ-law round-trip, noise) so models match real calls.
3. `training/eval_stt.py` — WER/CER per language on held-out sets;
   release gate: no language regresses >1pt vs baseline.
4. `training/finetune_whisper.py` — fine-tune Whisper-small /
   IndicConformer on a Kathbath+IndicVoices subset; export ONNX for
   `va-stt` local inference.
5. `eval/golden_calls/` — scripted end-to-end calls per language
   (booking, status, complaint, handoff, barge-in, silence, wrong
   language) run against the fake PSTN driver in CI.

## What "trained" means at ship time

- STT/TTS: pretrained Indic models, fine-tuned + gated by the WER
  harness above; per-language quality reported in the ship PR.
- Dialog: domain intents/slots + LLM tools, evaluated on golden calls.
- No caller audio is used for training without explicit consent and a
  data-processing record (DPDP).
