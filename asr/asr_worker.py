"""Qwen3-ASR sidecar worker (stdio JSON-lines protocol).

Launched by the Rust GUI (or by asr/test_client.py). Reads one JSON request per
line on stdin, writes one JSON response per line on stdout (UTF-8, flushed).
All diagnostics go to stderr so stdout stays protocol-clean.

Protocol
--------
startup (server -> client):
    {"type": "ready", "model": "...", "device": "cuda:0", "load_s": 12.3}
    {"type": "fatal", "error": "..."}            (then exit != 0)

requests (client -> server):
    {"type": "ping"}
    {"type": "transcribe", "id": 1, "mode": "partial"|"final",
     "sample_rate": 16000, "pcm_f32_b64": "<base64 little-endian float32 mono>",
     "language": null | "Chinese" | ...}
    {"type": "quit"}

responses (server -> client):
    {"type": "pong"}
    {"type": "result", "id": 1, "mode": "partial", "text": "...",
     "language": "Chinese", "elapsed_ms": 420.5, "audio_s": 1.8}
    {"type": "error", "id": 1, "error": "..."}
    {"type": "bye"}
"""

from __future__ import annotations

import argparse
import base64
import json
import sys
import time
import traceback
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent


def log(msg: str) -> None:
    print(f"[asr-worker {time.strftime('%H:%M:%S')}] {msg}", file=sys.stderr, flush=True)


def emit(obj: dict) -> None:
    sys.stdout.write(json.dumps(obj, ensure_ascii=False) + "\n")
    sys.stdout.flush()


class AsrEngine:
    def __init__(self, model_dir: str, device: str, max_new_tokens: int = 256) -> None:
        import torch

        from qwen_asr import Qwen3ASRModel

        t0 = time.time()
        self._torch = torch
        self.model = Qwen3ASRModel.from_pretrained(
            model_dir,
            dtype=torch.bfloat16,
            device_map=device,
            max_inference_batch_size=1,
            max_new_tokens=max_new_tokens,
        )
        self.load_s = time.time() - t0
        self.device = device
        log(
            f"model loaded in {self.load_s:.2f}s device={device} "
            f"vram={torch.cuda.memory_allocated() / 1e9:.2f}GB"
        )

    def transcribe(self, pcm_b64: str, sample_rate: int, language: str | None) -> tuple[str, str]:
        import numpy as np

        raw = base64.b64decode(pcm_b64)
        wav = np.frombuffer(raw, dtype="<f4")
        if wav.size == 0:
            return "", ""
        with self._torch.inference_mode():
            results = self.model.transcribe(
                audio=(wav.astype(np.float32, copy=False), int(sample_rate)),
                language=language or None,
            )
        r = results[0]
        return (r.text or "").strip(), (r.language or "")


def main() -> int:
    # Pipes on Chinese Windows default to GBK; the protocol and logs are UTF-8.
    sys.stdout.reconfigure(encoding="utf-8", newline="\n")
    sys.stderr.reconfigure(encoding="utf-8", errors="replace")

    ap = argparse.ArgumentParser(description="Qwen3-ASR stdio worker")
    ap.add_argument("--model", default=str(ROOT / "models" / "Qwen3-ASR-1.7B"))
    ap.add_argument("--device", default="cuda:0")
    ap.add_argument("--max-new-tokens", type=int, default=256)
    args = ap.parse_args()

    model_dir = Path(args.model)
    if not (model_dir / "config.json").exists():
        emit({"type": "fatal", "error": f"model dir incomplete: {model_dir}"})
        return 2

    try:
        engine = AsrEngine(str(model_dir), args.device, args.max_new_tokens)
    except Exception as exc:  # noqa: BLE001 - report any startup failure to the client
        log("startup failed:\n" + traceback.format_exc())
        emit({"type": "fatal", "error": f"{type(exc).__name__}: {exc}"})
        return 3

    emit({"type": "ready", "model": str(model_dir), "device": engine.device, "load_s": round(engine.load_s, 2)})
    log("ready; waiting for requests")

    for line in sys.stdin:
        line = line.strip()
        if not line:
            continue
        try:
            req = json.loads(line)
        except json.JSONDecodeError as exc:
            emit({"type": "error", "id": None, "error": f"bad json: {exc}"})
            continue

        rtype = req.get("type")
        rid = req.get("id")
        if rtype == "ping":
            emit({"type": "pong"})
        elif rtype == "quit":
            emit({"type": "bye"})
            log("quit requested")
            break
        elif rtype == "transcribe":
            t0 = time.time()
            try:
                pcm_b64 = req.get("pcm_f32_b64") or ""
                sr = int(req.get("sample_rate") or 16000)
                n_samples = (len(pcm_b64) // 4) * 3 // 4  # approximate for logging only
                text, lang = engine.transcribe(pcm_b64, sr, req.get("language"))
                elapsed_ms = (time.time() - t0) * 1000.0
                log(
                    f"id={rid} mode={req.get('mode')} bytes~{n_samples * 4} "
                    f"elapsed={elapsed_ms:.0f}ms lang={lang} text={text!r}"
                )
                emit(
                    {
                        "type": "result",
                        "id": rid,
                        "mode": req.get("mode", "final"),
                        "text": text,
                        "language": lang,
                        "elapsed_ms": round(elapsed_ms, 1),
                    }
                )
            except Exception as exc:  # noqa: BLE001 - keep worker alive on per-request failure
                log("transcribe failed:\n" + traceback.format_exc())
                emit({"type": "error", "id": rid, "error": f"{type(exc).__name__}: {exc}"})
        else:
            emit({"type": "error", "id": rid, "error": f"unknown request type: {rtype!r}"})

    return 0


if __name__ == "__main__":
    raise SystemExit(main())
