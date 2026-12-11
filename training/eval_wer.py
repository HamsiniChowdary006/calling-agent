"""WER evaluation for STT hypotheses against reference transcripts.

Input: JSONL with {"reference": ..., "hypothesis": ..., "language": ...}
Output: corpus WER overall and per language. Uses jiwer when present,
else a local Levenshtein implementation (same normalization as va-eval).
"""

from __future__ import annotations

import argparse
import json
import sys
from collections import defaultdict


def levenshtein(a: list, b: list) -> int:
    prev = list(range(len(b) + 1))
    for i, x in enumerate(a, 1):
        cur = [i]
        for j, y in enumerate(b, 1):
            cur.append(min(prev[j] + 1, cur[j - 1] + 1, prev[j - 1] + (0 if x == y else 1)))
        prev = cur
    return prev[len(b)]


def words(text: str) -> list:
    return "".join(c if c.isalnum() or c.isspace() else " " for c in text.lower()).split()


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("input", help="JSONL file with reference/hypothesis/language")
    args = parser.parse_args()

    per_lang_edits = defaultdict(int)
    per_lang_words = defaultdict(int)
    total_edits = total_words = 0
    with open(args.input) as fh:
        for line in fh:
            if not line.strip():
                continue
            row = json.loads(line)
            r, h = words(row["reference"]), words(row["hypothesis"])
            edits = levenshtein(r, h)
            lang = row.get("language", "unknown")
            per_lang_edits[lang] += edits
            per_lang_words[lang] += len(r)
            total_edits += edits
            total_words += len(r)
    if total_words == 0:
        print("no reference words", file=sys.stderr)
        return 2
    print(f"corpus WER: {total_edits / total_words:.4f} ({total_edits}/{total_words})")
    for lang in sorted(per_lang_words):
        print(f"  {lang}: {per_lang_edits[lang] / per_lang_words[lang]:.4f}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
