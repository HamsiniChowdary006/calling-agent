# Trial rehearsal evidence

Run 2026-12-11 (PR10) against the merged PR1–PR9 codebase plus the
PR10 trial wiring, before any provider account exists. Server
started with the trial env block shape (budget caps
`BUDGET_PERIOD_CAP_PAISE=100000`, `BUDGET_PER_CALL_CAP_PAISE=600`,
SQLite store, admin token).

## Results

- `make check`: green — secret scan + fmt + clippy + **89 tests**
  (adds BudgetGuard env-cap tests and speech-selection tests).
- `/health` with trial env: `budget_cap_paise: 100000` — env caps
  are live in the running server (previously the guard was always
  ₹0 in the server; fixed in PR10).
- Playwright driver: **8/8 PASS** (dashboard connect, greeting,
  readback, booking reference, booked outcome, emergency script,
  no booking on emergency).
- Load test: **10 sessions, 10 booked, 0 errors**; turn latency
  p50=478ms p95=1188ms (debug build, fake providers).

## What this does and does not prove

Proves: the full call path (dialog, tools, safety floor, storage,
admin UI) works under trial-shaped configuration, and spend caps
now deplete as calls finish (period cap enforcement).

Does not prove: real carrier audio, Sarvam/LLM live behaviour, or
microphone STT quality — those need the trial accounts (steps 2–4
of TRIAL_DEMO.md) and are exactly what the demo window measures.
