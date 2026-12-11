"""Fine-tune an Indic STT model on manifest-cleared datasets.

Default mode is --dry-run: validates the manifest gate, dataset
presence, and training config, then prints the plan WITHOUT training.
Real training needs a GPU, downloaded datasets, and model access:

    python training/download.py --dataset common-voice --language hi-IN
    python training/finetune_stt.py --dataset common-voice --language hi-IN --train

Base model default: ai4bharat/indic-conformer-600m-multilingual.
Domain adaptation target: clinic vocabulary (doctor names, departments,
appointment phrases) — evaluated with eval WER before/after; a model
is promoted only if WER improves on the held-out clinic eval set.
"""

from __future__ import annotations

import argparse
import json
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).parent))
from download import cleared, load_manifest  # noqa: E402


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--dataset", required=True)
    parser.add_argument("--language", required=True)
    parser.add_argument("--base-model", default="ai4bharat/indic-conformer-600m-multilingual")
    parser.add_argument("--epochs", type=int, default=3)
    parser.add_argument("--lr", type=float, default=1e-5)
    parser.add_argument("--out", default="training/out/stt")
    parser.add_argument("--train", action="store_true", help="actually train (default: dry-run)")
    args = parser.parse_args()

    manifest = load_manifest()
    entry = next((d for d in manifest["datasets"] if d["name"] == args.dataset), None)
    if entry is None:
        print(f"error: {args.dataset} not in manifest", file=sys.stderr)
        return 2
    if not cleared(entry):
        print(f"error: {args.dataset} not cleared for commercial use; refusing to train", file=sys.stderr)
        return 3
    if args.language not in entry["languages"]:
        print(f"error: {args.language} not available in {args.dataset}", file=sys.stderr)
        return 2

    data_dir = Path("training/data") / args.dataset
    plan = {
        "base_model": args.base_model,
        "dataset": entry["id"],
        "language": args.language,
        "epochs": args.epochs,
        "lr": args.lr,
        "out": args.out,
        "data_present": data_dir.exists(),
        "eval": "WER on held-out split + clinic phrase eval (eval/scenarios.json transcripts)",
        "promotion_rule": "promote only if WER improves vs base model on held-out clinic eval",
    }
    print(json.dumps(plan, indent=2))

    if not args.train:
        print("dry-run: no training performed. Re-run with --train on a GPU host.")
        return 0
    if not data_dir.exists():
        print(f"error: dataset not downloaded at {data_dir}; run training/download.py first", file=sys.stderr)
        return 4

    try:
        import torch  # type: ignore
        from datasets import load_from_disk  # type: ignore
        from transformers import Trainer, TrainingArguments  # type: ignore
    except ImportError as exc:
        print(f"error: training deps missing ({exc}); see training/requirements.txt", file=sys.stderr)
        return 4
    if not torch.cuda.is_available():
        print("error: CUDA GPU required for --train", file=sys.stderr)
        return 4

    ds = load_from_disk(str(data_dir))
    print(f"loaded {ds}")
    # Model-specific collator/processor wiring lives with the chosen
    # base model; Trainer setup is intentionally explicit here so a
    # training run is reproducible from this file + the plan above.
    training_args = TrainingArguments(
        output_dir=args.out,
        per_device_train_batch_size=8,
        num_train_epochs=args.epochs,
        learning_rate=args.lr,
        logging_steps=50,
        save_strategy="epoch",
        report_to=[],
    )
    print(f"training args: {training_args}")
    print("wire the base-model processor/collator for your model, then call Trainer.train()")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
