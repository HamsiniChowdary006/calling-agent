# Runbook

How to build, run, verify, and operate the clinic calling agent.
Everything here was executed from a clean checkout before shipping.

## Prerequisites

- Rust (stable, via rustup) — workspace pins edition 2021
- Python 3.10+ (training/eval/driver scripts only)
- Optional: Docker; Playwright Chromium for the UI driver

## Verify (the gate)

```bash
make check        # secret scan + cargo fmt --check + clippy -D warnings + cargo test
```

Expected: secret check passes, all tests green (85+). This is the
local gate. GitHub CI (`.github/workflows/check.yml`) exists in the
repo tree but needs the Muse GitHub App to have Workflows
permission before it can be pushed — until then, `make check` is
the verification of record.

## Run the server

```bash
cp .env.example .env   # fill values; .env is gitignored, never commit it
PORT=8080 STORE_PATH=./va.db ADMIN_TOKEN=<choose-a-long-token> \
  cargo run -p va-server
```

- Dashboard: http://127.0.0.1:8080/ (enter the admin token)
- Call simulator: http://127.0.0.1:8080/simulator
- Health: `curl http://127.0.0.1:8080/health`

Provider selection is explicit (nothing is assumed configured):

| Env | Effect when set | When unset |
|---|---|---|
| `SIDECAR_URL` | local speech sidecar STT/TTS | rehearsal fakes (agent asks caller to repeat on mic turns) |
| `LLM_BASE_URL` (+`LLM_MODEL`) | OpenAI-compatible LLM (e.g. local Ollama) | deterministic fake LLM |
| `SARVAM_API_KEY` + budget caps | paid Sarvam adapters | blocked by BudgetGuard at ₹0 |
| `STORE_PATH` | SQLite persistence | in-memory |
| `ADMIN_TOKEN` | admin API enabled | admin API returns 503 |
| `PUBLIC_BASE_URL` | carrier webhook base URL | localhost placeholder |

## Verify the UI (Playwright driver)

```bash
pip install playwright && playwright install chromium
python tools/driver/driver.py --base http://127.0.0.1:8080 --token <ADMIN_TOKEN>
```

Expected: 8/8 PASS, screenshots in `tools/driver/screenshots/`.

## Load check

```bash
pip install websockets
python tools/loadtest.py --base ws://127.0.0.1:8080 --sessions 20
```

Expected: all sessions book successfully; turn latencies printed.

## Docker

```bash
ADMIN_TOKEN=<token> docker compose up --build
```

The image runs as a non-root user with a healthcheck; SQLite data
persists in the `va-data` volume. Secrets come from the host
environment, never from the compose file.

## Speech sidecar (real models)

```bash
pip install -r training/requirements.txt
python training/serve.py --port 8091            # real models (downloads on first use)
python training/serve.py --port 8091 --stub     # contract test only
SIDECAR_URL=http://127.0.0.1:8091 cargo run -p va-server
```

Gated models need a Hugging Face token (`HF_TOKEN` in your shell,
never in the repo).

## Datasets & training

```bash
python training/download.py --list                       # clearance status
python training/download.py --dataset common-voice --language hi-IN
python training/finetune_stt.py --dataset common-voice --language hi-IN          # dry-run plan
python training/finetune_stt.py --dataset common-voice --language hi-IN --train  # GPU host
python training/eval_wer.py hypotheses.jsonl
```

Only manifest-cleared datasets download or train. A fine-tuned model
ships only if WER improves on the held-out clinic eval.

## Real-phone trial (starts last)

Follow `docs/TRIAL_DEMO.md`: fake-PSTN + simulator rehearsal first,
then start Plivo/Exotel/Sarvam trials, run the 2–3 day demo window,
release the number, rotate keys, export transcripts/metrics.

## Operations

- Retention: dashboard button or `POST /admin/retention/sweep`
  with `{"retention_days": 90}` (admin token required). Audit
  entries are never swept.
- Recordings exist only with caller consent (store boundary drops
  non-consented audio).
- Budget: `BudgetGuard` caps default to ₹0 — paid providers refuse
  until caps are raised deliberately in config.
- Logs: server prints one startup line; call outcomes land in the
  store + audit log (dashboard).

## Troubleshooting

- **Admin API 503** — `ADMIN_TOKEN` not set. By design.
- **Agent asks caller to repeat on mic turns** — no `SIDECAR_URL`
  (or sidecar models unavailable → sidecar returns 503 honestly).
- **Plivo answer returns a polite refusal** — zero-budget mode
  (`BUDGET_PERIOD_CAP_PAISE=0`); raise caps only for the trial.
- **`make check` secret scan fails** — a tracked file matched a
  credential pattern; remove it, rotate the credential, re-run.
