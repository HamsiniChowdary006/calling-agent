"""Dataset downloader gated by the manifest license policy.

Refuses any dataset that is not cleared for commercial use in
training/datasets.json (allowlisted license + human-verified flag).
Nothing is downloaded on assumption.

Usage:
    python training/download.py --list
    python training/download.py --dataset common-voice --language hi-IN
"""

from __future__ import annotations

import argparse
import json
import sys
from pathlib import Path

COMMERCIAL_LICENSES = {"mit", "apache-2.0", "cc-by-4.0", "cc-by-3.0", "cc0-1.0", "cc-by-sa-4.0"}
MANIFEST = Path(__file__).with_name("datasets.json")


def load_manifest() -> dict:
    return json.loads(MANIFEST.read_text())


def cleared(entry: dict) -> bool:
    return bool(entry.get("license_verified")) and entry.get("license", "").lower() in COMMERCIAL_LICENSES


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--list", action="store_true", help="list manifest datasets and clearance")
    parser.add_argument("--dataset", help="dataset name from the manifest")
    parser.add_argument("--language", help="BCP-47 language subset, e.g. hi-IN")
    parser.add_argument("--out", default="training/data", help="output directory")
    args = parser.parse_args()

    manifest = load_manifest()
    if args.list:
        for entry in manifest["datasets"]:
            status = "CLEARED" if cleared(entry) else "NOT CLEARED"
            print(f"{entry['name']:16} {status:12} license={entry['license']} verified={entry['license_verified']}")
        return 0

    if not args.dataset:
        parser.error("--dataset is required (or use --list)")

    entry = next((d for d in manifest["datasets"] if d["name"] == args.dataset), None)
    if entry is None:
        print(f"error: {args.dataset} not in manifest", file=sys.stderr)
        return 2
    if not cleared(entry):
        print(
            f"error: {entry['name']} is not cleared for commercial use "
            f"(license={entry['license']}, verified={entry['license_verified']}). "
            "Verify the dataset card license and update the manifest first.",
            file=sys.stderr,
        )
        return 3
    if args.language and args.language not in entry["languages"]:
        print(f"error: {args.language} not in {entry['name']} languages {entry['languages']}", file=sys.stderr)
        return 2

    try:
        from datasets import load_dataset  # type: ignore
    except ImportError:
        print("error: `pip install datasets` required (see training/requirements.txt)", file=sys.stderr)
        return 4

    print(f"downloading {entry['id']} ({entry['source']}) language={args.language or 'all'}")
    ds = load_dataset(entry["id"], args.language.lower() if args.language else None)
    out = Path(args.out) / entry["name"]
    out.mkdir(parents=True, exist_ok=True)
    ds.save_to_disk(str(out))
    print(f"saved to {out}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
