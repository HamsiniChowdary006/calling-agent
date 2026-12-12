# Trial demo runbook (₹0: free credits, then pause)

Owner decision (2026-12-11): demo on real phone lines using trial
credits only, then pause — no paid plan is started. This is the
step-by-step checklist. Rehearsal evidence: `docs/TRIAL_REHEARSAL.md`.

## Golden rule: start trials LAST

Trial clocks are short (Exotel ~7 days; Plivo free credits
time-boxed). Code is already proven (89 tests, driver, load test).
Work this list top to bottom; do not create provider accounts until
step 4.

## Step 0 — Rehearsal (no accounts, ₹0) ✅ done 2026-12-11

- [x] `make check` green (89 tests)
- [x] Playwright driver 8/8 (dashboard, booking, emergency)
- [x] Load test 10/10 concurrent bookings with trial budget env set
- [ ] Optional: browser-mic rehearsal with local sidecar models
      (`training/serve.py`) in en/hi/te — needs model downloads

## Step 1 — Public URL for webhooks (no account)

Plivo/Exotel must reach this server over HTTPS/WSS. Free option:

```bash
# Cloudflare quick tunnel (no account needed for a demo window)
cloudflared tunnel --url http://localhost:8080
# -> prints https://<random>.trycloudflare.com
```

Set `PUBLIC_BASE_URL=https://<random>.trycloudflare.com`. The tunnel
URL changes on restart — update the provider console if it does.

## Step 2 — Sarvam account (quality A/B, ₹100 credits)

1. Sign up at sarvam.ai, create an API key (dashboard → API keys).
2. Put it in `.env` as `SARVAM_API_KEY` (never in chat/git).
3. Start the server with the trial env block below; speech switches
   to Sarvam automatically (sidecar still wins if `SIDECAR_URL` set).
4. A/B: run the golden calls in the simulator with Sarvam, then with
   the local sidecar, and compare transcripts/latency.

## Step 3 — LLM key (free tier)

Any OpenAI-compatible endpoint works via `LLM_BASE_URL` + `LLM_MODEL`
+ `LLM_API_KEY` (e.g. Gemini's OpenAI-compatible endpoint or Sarvam
chat). Rule: no caller PII to free tiers beyond the live turn text;
transcripts stay in our store, redacted.

## Step 4 — Plivo India (primary) — trial clock starts here

1. Sign up choosing the **India** region (cannot change later).
2. Complete KYC (GST/Udyam/CIN as applicable) — Indian DIDs require
   business verification even on trials.
3. Rent ONE India DID (₹200/mo list; trial credits cover it).
4. Create an application: Answer URL =
   `https://<tunnel>/webhooks/plivo/answer` (POST). Attach the DID.
5. Put `PLIVO_AUTH_ID` / `PLIVO_AUTH_TOKEN` in `.env`. Signature V3
   verification is enforced automatically once the token is set.
6. Console alerts: usage alert at 50% and 80% of credits.

Exotel alternative: Voicebot applet → bot URL
`https://<tunnel>/webhooks/exotel/bot`; set `EXOTEL_API_KEY` /
`EXOTEL_API_TOKEN` (Basic-auth verified).

## Step 5 — Trial env block (.env)

```bash
APP_ENV=development
PORT=8080
PUBLIC_BASE_URL=https://<tunnel-host>
STORE_PATH=./data/va.db
ADMIN_TOKEN=<32+ random chars>
PLIVO_AUTH_ID=<from console>
PLIVO_AUTH_TOKEN=<from console>
SARVAM_API_KEY=<from console>
LLM_BASE_URL=<openai-compatible base>
LLM_MODEL=<model id>
LLM_API_KEY=<key>
BUDGET_PERIOD_CAP_PAISE=100000   # = trial credit value (₹1,000)
BUDGET_PER_CALL_CAP_PAISE=600    # ₹6 — a 3-min Sarvam call ≈ ₹4.91
BUDGET_PER_CALL_MAX_MINUTES=5
```

Verify: `curl localhost:8080/health` shows `budget_cap_paise:100000`.
At ₹0 caps the webhooks answer politely and refuse paid calls — that
is the safety default, not a bug.

## Step 6 — Demo window (2–3 days)

Run `eval/golden_calls/clinic.md` from real phones, ≥2 carriers,
en/hi/te minimum (emergency also code-mixed). Capture per call:
first-audio latency feel, transcript quality, barge-in behaviour,
booking correctness, CDR cost vs the ₹4.91 estimate. Dashboard at
`/` shows calls/bookings/audit live.

Success criteria: booking completes end-to-end on a real call in
each of en/hi/te; emergency script triggers correctly; no call
exceeds the per-call cap; guard period spend stays within credits.

## Step 7 — Pause / teardown

1. Release the DID in the Plivo console (stops number rent).
2. Rotate/suspend every trial key (Plivo token, Sarvam, LLM).
3. Export transcripts + CDRs from the admin API; write the demo
   report (WER samples, latency p50/p95, task success, cost/call,
   go/no-go for a paid pilot).
4. `POST /admin/retention/sweep` or delete `data/va.db` per clinic
   retention choice.

## Costs recap

Trial: ₹0 out of pocket while credits last (Plivo ~₹1,000 credits,
Sarvam ₹100, Exotel ₹500/7d — verify in consoles). Paid pilot
estimate if budget lifts: ~₹815/month incl. GST at 100 calls/month
(see ZERO_BUDGET.md).


## College path (no business documents) — Twilio trial

Indian DIDs need GST/CIN/Udyam KYC; a college project has none.
Twilio's trial needs only name/email/phone (no card), includes a
trial number and 75 voice minutes, and the adapter is built (PR11):

1. Sign up at twilio.com/try-twilio; note the trial number.
2. Number → Voice configuration → webhook: POST
   `https://<tunnel>/webhooks/twilio/voice`.
3. `.env`: `TWILIO_AUTH_TOKEN=<console auth token>` plus the trial
   budget block above (period cap = value you are willing to burn;
   Twilio telephony estimates ≈110 paise/min in CDRs).
4. Call the US trial number from your phone (international dialing
   charges apply on your mobile plan, or use a VoIP app). Trial
   accounts play a short Twilio announcement first — expected.
5. Teardown: release the number / let the 30-day trial expire,
   rotate the auth token.
