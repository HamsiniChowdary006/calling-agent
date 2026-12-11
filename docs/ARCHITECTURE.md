# Architecture

## Why Rust

The media path is latency- and concurrency-bound, not model-bound. A
single Rust process (tokio) holds many isolated call sessions with flat
per-call overhead; each call is an async task chain with bounded queues,
so one bad call cannot stall another. Model inference (VAD/STT/TTS local
options) runs on a dedicated pool, never on async workers.

## Pipeline (per call)

1. **Transport in** — provider WebSocket media stream. Plivo: μ-law 8kHz
   (linear PCM 8/16kHz available). Exotel Voicebot: 16-bit PCM 8kHz.
   SIP/LiveKit bridge is a Phase-2 transport behind the same trait.
2. **Audio** — decode to PCM, resample to 16kHz, 20ms frames. Silero VAD
   (ONNX via `ort`) emits backdated speech start/stop; a turn model
   decides end-of-turn so numbers/dates are not cut mid-phrase.
3. **STT** — streaming; finalize immediately at VAD stop. Primary:
   Sarvam Saaras (23-language auto-detect, tuned for 8kHz telephony,
   code-mix modes). Local fallback: IndicConformer/Whisper ONNX.
   Language detection feeds dialog language + TTS voice selection.
4. **Dialog + LLM** — streaming LLM with tool calls (booking, status
   lookup, CRM). The dialog core (`va-core`) owns state, slots, epochs
   and handoff; the LLM never owns call state. Context is cut to text
   actually played to the caller.
5. **Segmenter** — clause-level splitting of streaming LLM text; first
   clause goes to TTS after a few words, not after the full reply.
6. **TTS** — streaming; Primary: Sarvam Bulbul (11 languages). Local
   fallback: Piper/IndicTTS ONNX. Audio cut to 20ms frames at call rate.
7. **Transport out** — paced playback tracking what was actually played;
   barge-in issues an immediate Clear and bumps the epoch so stale TTS
   frames are dropped.

## Latency budget (caller stops speaking -> first bot audio)

| Stage | Budget |
|---|---|
| VAD endpoint + turn decision | 300–500 ms |
| STT final | 200–400 ms |
| LLM first clause | 300–600 ms |
| TTS first byte | 200–400 ms |
| **Total target** | **< 1.2 s typical** |
| Barge-in clear | < 100 ms |

## Crates

- `va-core` — state machine, epochs, languages, intents/slots, PII. Pure.
- `va-audio` (PR2) — codecs, resampling, VAD, turn detection.
- `va-stt`, `va-tts`, `va-llm` (PR4) — provider traits + implementations.
- `va-telephony` (PR3) — Plivo/Exotel/Twilio adapters, webhook signing.
- `va-storage` (PR5) — Postgres (sqlx), Redis sessions, S3 recordings.
- `va-server` — axum HTTP/WS, webhooks, metrics, admin API.

## Deployment

Docker image per service; media + API must run in an India region
(TRAI media-anchoring for Indian calls). Stateless call workers behind
a load balancer; session state in Redis; recordings/transcripts in
Postgres+S3 with retention policy. Prometheus metrics per stage
(latency histograms, WER samples, handoff rate, cost per call).
