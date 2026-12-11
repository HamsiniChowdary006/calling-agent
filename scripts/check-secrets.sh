#!/usr/bin/env bash
# Fail if a secret file is tracked or a known key pattern appears in
# tracked files. Runs as part of `make check` and in CI.
set -euo pipefail
cd "$(git rev-parse --show-toplevel)"

fail=0

# 1. Secret files must never be tracked (.env.example is allowed).
tracked_secret_files="$(git ls-files | grep -E '(^|/)\.env(\..+)?$|\.(pem|key|p12|pfx|keystore)$|(^|/)(id_rsa|id_ed25519)' | grep -v '\.env\.example$' || true)"
if [ -n "$tracked_secret_files" ]; then
  echo "FAIL: secret files tracked by git:"; echo "$tracked_secret_files"; fail=1
fi

# 2. Known credential patterns in tracked files.
patterns='sk-[A-Za-z0-9]{20,}|ghp_[A-Za-z0-9]{30,}|github_pat_[A-Za-z0-9_]{30,}|AKIA[0-9A-Z]{16}|-----BEGIN [A-Z ]*PRIVATE KEY-----|xox[baprs]-[A-Za-z0-9-]{10,}|AIza[0-9A-Za-z_-]{30,}|hf_[A-Za-z0-9]{30,}'
hits="$(git grep -nIE "$patterns" -- . ':(exclude)scripts/check-secrets.sh' ':(exclude).gitleaks.toml' || true)"
if [ -n "$hits" ]; then
  echo "FAIL: possible credentials in tracked files:"; echo "$hits"; fail=1
fi

# 3. Non-empty assignments for known secret names in tracked non-example files.
hits2="$(git grep -nIE '(PLIVO_AUTH_TOKEN|EXOTEL_API_KEY|SARVAM_API_KEY|OPENAI_API_KEY|GEMINI_API_KEY|LLM_API_KEY|HF_TOKEN)[[:space:]]*=[[:space:]]*[^[:space:]#]{8,}' -- . ':(exclude).env.example' ':(exclude)scripts/check-secrets.sh' ':(exclude)docs/*' ':(exclude)*.md' || true)"
if [ -n "$hits2" ]; then
  echo "FAIL: secret assignment with a value in tracked files:"; echo "$hits2"; fail=1
fi

if [ "$fail" -ne 0 ]; then
  echo "Secret check FAILED. Rotate any exposed key first, then remove it."
  exit 1
fi
echo "Secret check passed: no tracked secret files or credential patterns."
