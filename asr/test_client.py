"""T2 verification client: drive asr_worker.py over the stdio JSON-lines protocol.

Spawns `asr/asr_worker.py` with the project venv python, waits for `ready`,
then sends 3 real wav segments as raw float32 16k PCM and checks each response
is non-empty Chinese text with a matching completion id.

Usage:
    .venv/Scripts/python.exe asr/test_client.py [--worker-log path] [--out path]
"""

from __future__ import annotations

import argparse
import base64
import json
import subprocess
import sys
import threading
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
VENV_PY = ROOT / ".venv" / "Scripts" / "python.exe"
WORKER = ROOT / "asr" / "asr_worker.py"
SAMPLES = ROOT / "asr" / "samples"


def load_pcm16k(path: Path) -> bytes:
    import numpy as np
    import soundfile as sf

    wav, sr = sf.read(str(path), dtype="float32")
    if wav.ndim > 1:
        wav = wav.mean(axis=1)
    if sr != 16000:
        import soxr

        wav = soxr.resample(wav, sr, 16000)
    return np.asarray(wav, dtype="<f4").tobytes()


def make_segments() -> list[tuple[str, bytes]]:
    """Three real speech segments: zh sample, en sample, and a TTS-free zh slice."""
    zh = load_pcm16k(SAMPLES / "asr_zh.wav")
    en = load_pcm16k(SAMPLES / "asr_en.wav")
    zh_samples = len(zh) // 4
    # Split zh in half -> two distinct real speech utterances + en sample.
    mid = (zh_samples // 2) * 4  # keep 4-byte alignment
    return [
        ("zh_full", zh),
        ("zh_half", zh[:mid]),
        ("en_full", en),
    ]


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--worker-log", default=str(ROOT / "tmp" / "loop-factory" / "voice-asr-live" / "evidence" / "T2-worker.log"))
    ap.add_argument("--out", default=str(ROOT / "tmp" / "loop-factory" / "voice-asr-live" / "evidence" / "T2-client.log"))
    args = ap.parse_args()
    Path(args.worker_log).parent.mkdir(parents=True, exist_ok=True)

    python = str(VENV_PY if VENV_PY.exists() else Path(sys.executable))
    import os

    env = dict(os.environ, PYTHONUTF8="1", PYTHONIOENCODING="utf-8")
    proc = subprocess.Popen(
        [python, str(WORKER)],
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        text=True,
        encoding="utf-8",
        errors="replace",
        env=env,
        bufsize=1,
    )

    worker_log = open(args.worker_log, "w", encoding="utf-8")

    def pump_stderr() -> None:
        assert proc.stderr is not None
        for line in proc.stderr:
            worker_log.write(line)
            worker_log.flush()

    t = threading.Thread(target=pump_stderr, daemon=True)
    t.start()

    out_lines: list[str] = []

    def log(msg: str) -> None:
        print(msg, flush=True)
        out_lines.append(msg)

    assert proc.stdout is not None and proc.stdin is not None

    def read_msg() -> dict:
        line = proc.stdout.readline()
        if not line:
            raise RuntimeError("worker closed stdout unexpectedly")
        return json.loads(line)

    def send(obj: dict) -> None:
        proc.stdin.write(json.dumps(obj, ensure_ascii=False) + "\n")
        proc.stdin.flush()

    t_start = time.time()
    first = read_msg()
    log(f"startup: {json.dumps(first, ensure_ascii=False)}")
    if first.get("type") != "ready":
        log("FAIL: worker not ready")
        return 1
    log(f"ready_after_s={time.time() - t_start:.2f}")

    send({"type": "ping"})
    pong = read_msg()
    log(f"ping: {json.dumps(pong, ensure_ascii=False)}")
    ok = pong.get("type") == "pong"

    segments = make_segments()
    for i, (name, pcm) in enumerate(segments, start=1):
        b64 = base64.b64encode(pcm).decode("ascii")
        t0 = time.time()
        send(
            {
                "type": "transcribe",
                "id": i,
                "mode": "final",
                "sample_rate": 16000,
                "pcm_f32_b64": b64,
                "language": None,
            }
        )
        resp = read_msg()
        elapsed = time.time() - t0
        log(
            f"seg{i} name={name} audio_s={len(pcm) / 4 / 16000:.2f} resp={json.dumps(resp, ensure_ascii=False)} "
            f"roundtrip_s={elapsed:.2f}"
        )
        text = (resp.get("text") or "").strip()
        good = resp.get("type") == "result" and resp.get("id") == i and bool(text)
        if i <= 2:
            good = good and bool(resp.get("language")) and any("\u4e00" <= ch <= "\u9fff" for ch in text)
        log(f"seg{i} check: {'PASS' if good else 'FAIL'}")
        ok = ok and good

    send({"type": "quit"})
    bye = read_msg()
    log(f"quit: {json.dumps(bye, ensure_ascii=False)}")
    ok = ok and bye.get("type") == "bye"
    try:
        proc.wait(timeout=15)
    except subprocess.TimeoutExpired:
        proc.kill()
    t.join(timeout=3)
    worker_log.close()
    log(f"worker_exit={proc.returncode}")
    log(f"RESULT: {'PASS' if ok else 'FAIL'}")
    Path(args.out).write_text("\n".join(out_lines) + "\n", encoding="utf-8")
    return 0 if ok else 1


if __name__ == "__main__":
    raise SystemExit(main())
