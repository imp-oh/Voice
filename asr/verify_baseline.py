"""T1 baseline: load local Qwen3-ASR-1.7B and transcribe one wav file.

Usage:
    .venv/Scripts/python.exe asr/verify_baseline.py [--audio path.wav] [--language Chinese]
"""

from __future__ import annotations

import argparse
import sys
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent


def main() -> int:
    ap = argparse.ArgumentParser(description="Verify Qwen3-ASR-1.7B baseline inference")
    ap.add_argument("--model", default=str(ROOT / "models" / "Qwen3-ASR-1.7B"))
    ap.add_argument("--audio", default=str(ROOT / "asr" / "samples" / "asr_zh.wav"))
    ap.add_argument("--language", default=None, help="e.g. Chinese; default auto-detect")
    args = ap.parse_args()

    import numpy as np
    import soundfile as sf
    import torch

    from qwen_asr import Qwen3ASRModel

    model_dir = Path(args.model)
    if not (model_dir / "config.json").exists():
        print(f"[baseline] model dir incomplete: {model_dir}", file=sys.stderr)
        return 2
    if not torch.cuda.is_available():
        print("[baseline] CUDA not available", file=sys.stderr)
        return 3

    wav, sr = sf.read(args.audio, dtype="float32")
    if wav.ndim > 1:
        wav = wav.mean(axis=1)
    print(f"[baseline] audio={args.audio} sr={sr} dur={len(wav) / sr:.2f}s", flush=True)

    t0 = time.time()
    model = Qwen3ASRModel.from_pretrained(
        str(model_dir),
        dtype=torch.bfloat16,
        device_map="cuda:0",
        max_inference_batch_size=1,
        max_new_tokens=256,
    )
    load_s = time.time() - t0
    print(
        f"[baseline] model loaded in {load_s:.2f}s "
        f"vram={torch.cuda.memory_allocated() / 1e9:.2f}GB",
        flush=True,
    )

    t1 = time.time()
    results = model.transcribe(audio=(np.asarray(wav, dtype=np.float32), sr), language=args.language)
    infer_s = time.time() - t1
    r = results[0]
    print(f"[baseline] infer_time={infer_s:.2f}s language={r.language}")
    print(f"[baseline] text={r.text}")
    return 0 if (r.text or "").strip() else 1


if __name__ == "__main__":
    raise SystemExit(main())
