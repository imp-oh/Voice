# -*- coding: utf-8 -*-
"""CosyVoice2 streaming TTS sidecar (stdio JSON lines, UTF-8).

Protocol (one JSON object per line):
  -> {"type":"tts","id":1,"text":"...","speed":1.0}
     {"type":"cancel"}            cancel the utterance currently being synthesized
     {"type":"ping"} / {"type":"quit"}
  <- {"type":"ready","model":"...","device":"cuda:0","load_s":3.2,"sample_rate":24000}
     {"type":"audio","id":1,"chunk":1,"sample_rate":24000,"pcm_f32_b64":"<base64 LE f32 mono>"}
     {"type":"done","id":1,"chunks":3,"elapsed_ms":1234,"audio_s":3.21,"first_ms":420}
     {"type":"error","id":1,"error":"..."} / {"type":"fatal","error":"..."} / {"type":"pong"} / {"type":"bye"}

Only the newest queued request is kept; a newly arriving request (or "cancel") aborts the
in-flight stream after its current audio chunk so a stop/new read feels immediate.
"""
import argparse
import base64
import json
import os
import sys
import threading
import time

_emit_lock = threading.Lock()


def emit(obj):
    with _emit_lock:
        sys.stdout.write(json.dumps(obj, ensure_ascii=False) + "\n")
        sys.stdout.flush()


def main():
    sys.stdout.reconfigure(encoding="utf-8", newline="\n")
    sys.stderr.reconfigure(encoding="utf-8", errors="replace")

    ap = argparse.ArgumentParser()
    ap.add_argument("--model", required=True)
    ap.add_argument("--cosyvoice-root", default=None)
    ap.add_argument("--prompt-wav", default=None)
    ap.add_argument("--prompt-text", default="希望你以后能够做的比我还好呦。")
    ap.add_argument("--fp16", action="store_true")
    args = ap.parse_args()

    root = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
    cv_root = args.cosyvoice_root or os.path.join(root, "tts", "CosyVoice")
    sys.path.insert(0, cv_root)
    sys.path.insert(0, os.path.join(cv_root, "third_party", "Matcha-TTS"))
    prompt_wav = args.prompt_wav or os.path.join(cv_root, "asset", "zero_shot_prompt.wav")

    try:
        import torch
        from cosyvoice.cli.cosyvoice import CosyVoice2
        from cosyvoice.utils.common import set_all_random_seed
    except Exception as e:  # noqa: BLE001
        emit({"type": "fatal", "error": f"导入语音播报依赖失败：{e}"})
        return

    # ---- request reader thread -------------------------------------------------
    pending = {}
    cond = threading.Condition()
    state = {"quit": False, "newest": None}

    def reader():
        while True:
            line = sys.stdin.readline()
            if not line:
                with cond:
                    state["quit"] = True
                    cond.notify()
                return
            line = line.strip()
            if not line:
                continue
            try:
                msg = json.loads(line)
            except Exception as e:  # noqa: BLE001
                emit({"type": "error", "id": None, "error": f"无法解析请求：{e}"})
                continue
            t = msg.get("type")
            if t == "tts":
                mid = int(msg.get("id", 0))
                with cond:
                    pending[mid] = msg
                    state["newest"] = mid
                    cond.notify()
            elif t == "cancel":
                with cond:
                    pending.clear()
                    state["newest"] = -1
                    cond.notify()
            elif t == "ping":
                emit({"type": "pong"})
            elif t == "quit":
                with cond:
                    state["quit"] = True
                    cond.notify()
                return

    threading.Thread(target=reader, name="tts-stdin", daemon=True).start()

    # ---- load model ------------------------------------------------------------
    t0 = time.time()
    try:
        engine = CosyVoice2(args.model, load_jit=False, load_trt=False, load_vllm=False, fp16=bool(args.fp16))
        if args.prompt_text:
            engine.add_zero_shot_spk(args.prompt_text, prompt_wav, "default")
    except Exception as e:  # noqa: BLE001
        import traceback
        traceback.print_exc()
        emit({"type": "fatal", "error": f"加载语音模型失败：{e}"})
        return
    emit({
        "type": "ready",
        "model": args.model,
        "device": "cuda:0" if torch.cuda.is_available() else "cpu",
        "load_s": round(time.time() - t0, 2),
        "sample_rate": int(engine.sample_rate),
    })

    # ---- job loop --------------------------------------------------------------
    while True:
        with cond:
            while not state["quit"] and not pending:
                cond.wait()
            if not pending:
                break
            mid = max(pending.keys())
            req = pending.pop(mid)
            pending.clear()
        text = (req.get("text") or "").strip()
        try:
            speed = float(req.get("speed") or 1.0)
        except Exception:
            speed = 1.0
        mid = int(req.get("id", mid))
        if not text:
            emit({"type": "done", "id": mid, "chunks": 0, "elapsed_ms": 0, "audio_s": 0.0})
            continue

        t1 = time.time()
        n = 0
        dur = 0.0
        first_ms = None
        cancelled = False
        gen = None
        try:
            set_all_random_seed(0)
            gen = engine.inference_zero_shot(
                tts_text=text,
                prompt_text="",
                prompt_wav="",
                zero_shot_spk_id="default",
                stream=True,
                speed=speed,
            )
            for out in gen:
                with cond:
                    newest = state["newest"]
                    quit_now = state["quit"]
                if newest != mid or quit_now:
                    cancelled = True
                    break
                wav = out["tts_speech"]
                arr = wav.detach().cpu().numpy().reshape(-1).astype("float32") if hasattr(wav, "detach") else wav.reshape(-1).astype("float32")
                n += 1
                dur += len(arr) / engine.sample_rate
                if first_ms is None:
                    first_ms = round((time.time() - t1) * 1000)
                emit({
                    "type": "audio",
                    "id": mid,
                    "chunk": n,
                    "sample_rate": int(engine.sample_rate),
                    "pcm_f32_b64": base64.b64encode(arr.tobytes()).decode("ascii"),
                })
            if cancelled:
                try:
                    if gen is not None:
                        gen.close()
                except Exception:
                    pass
            else:
                emit({
                    "type": "done",
                    "id": mid,
                    "chunks": n,
                    "elapsed_ms": round((time.time() - t1) * 1000),
                    "audio_s": round(dur, 2),
                    "first_ms": first_ms,
                })
        except Exception as e:  # noqa: BLE001
            import traceback
            traceback.print_exc()
            emit({"type": "error", "id": mid, "error": str(e)})

    emit({"type": "bye"})


if __name__ == "__main__":
    main()
