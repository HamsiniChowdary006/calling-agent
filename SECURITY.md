# Security policy

This service handles phone calls for clinics. Treat every credential
and every byte of caller data as sensitive.

## Secret handling (non-negotiable)

- **No secret is ever committed.** `.env` and key material are
  gitignored; `.env.example` contains placeholders only.
- Secrets load from environment variables (or a secret manager in
  production) through `va_core::config::SecretString`, which redacts
  itself in `Debug`/`Display` output so keys cannot leak into logs.
- Production mode refuses placeholder, empty, or too-short secrets at
  startup instead of failing open.
- Use separate dev/trial/production keys per provider, least-privilege
  scopes, and rotate after every trial or demo. The repo owner
  rotates/suspends keys; keys are never shared in chat or issues.
- If a secret is ever committed or pasted anywhere: rotate it first,
  then purge history. Rotation is the fix; deletion is not.

## Layers that enforce this

1. `.gitignore` blocks env files, keys, recordings, transcripts, DBs.
2. `scripts/check-secrets.sh` (part of `make check`) fails if a secret
   file is tracked or a known key pattern appears in tracked files.
3. `.gitleaks.toml` + pre-commit hook scan before commit.
4. CI runs gitleaks + `cargo audit` on every PR.
5. GitHub settings the owner enables once (Settings → Code security):
   secret scanning, push protection, Dependabot alerts; branch
   protection on `main` requiring PRs and passing checks.
6. Webhooks verify provider signatures (PR3); admin APIs require
   auth (PR5); recordings are off by default and consent-gated.

## Data protection

- Bookings store the minimum needed (name, phone last-4 in the domain
  layer, department, slot). No symptom or diagnosis data is stored.
- Phone numbers are masked in logs; long digit runs (OTPs, account
  numbers) are redacted from transcripts.
- Caller audio/transcripts never enter training data without explicit
  consent and a data-processing record (DPDP).

## Reporting

Report vulnerabilities privately to the repo owner (GitHub Security
Advisories / private contact), never in a public issue with exploit
detail or real caller data attached.
