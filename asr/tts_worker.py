# -*- coding: utf-8 -*-
"""Streaming TTS sidecar (stdio JSON lines, UTF-8) with pluggable engines.

Engines (`--engine`):
  - cosyvoice2 (default): CosyVoice2-0.5B, style instruction + WSOLA speed
  - kokoro: Kokoro-82M-v1.1-zh, tiny/fast Chinese+English, speaker voices + native speed

Protocol (one JSON object per line):
  -> {"type":"tts","id":1,"text":"...","speed":1.0,"style":"","voice":"","ref_wav":"","ref_text":""}
     {"type":"cancel"}            cancel the utterance currently being synthesized
     {"type":"ping"} / {"type":"quit"}
  <- {"type":"ready","model":"...","device":"cuda:0","load_s":3.2,"sample_rate":24000}
     {"type":"audio","id":1,"chunk":1,"sample_rate":24000,"pcm_f32_b64":"<base64 LE f32 mono>"}
     {"type":"done","id":1,"chunks":3,"sentences":2,"elapsed_ms":1234,"audio_s":3.21,"first_ms":420}
     {"type":"error","id":1,"error":"..."} / {"type":"fatal","error":"..."} / {"type":"pong"} / {"type":"bye"}

Notes:
- `style` empty -> zero-shot with the bundled reference voice ("default" speaker cache).
- `style` non-empty -> voice-style instruction (CosyVoice2 instruct2); `<|endofprompt|>` is appended
  automatically. Examples: "用温柔、亲切的年轻女声说这句话。" / "用低沉、沉稳的男声说这句话。"
- `voice` selects a Kokoro speaker id (e.g. "zf_001", "zm_009"); ignored by CosyVoice2.
  Kokoro's native speed predictor applies `speed` directly; no WSOLA needed.
- `ref_wav` (CosyVoice2 only) enables zero-shot voice cloning from a user reference clip
  (wav/flac/ogg/mp3, >=16 kHz, <=30 s). With `ref_text` the speaker embedding is cached via
  add_zero_shot_spk; without it cross-lingual mode is used. `style` is ignored when cloning.
- Long text is split into sentence-sized chunks and synthesized one chunk after another, streaming
  every audio chunk immediately, so playback starts after the first short sentence and long
  articles keep playing while later sentences are still being generated.
- Only the newest queued request is kept; a newer request (or "cancel") aborts the in-flight
  utterance after its current audio chunk so a stop/new read feels immediate.
"""
import argparse
import base64
import json
import os
import re
import sys
import threading
import time

import numpy as np

_emit_lock = threading.Lock()


def emit(obj):
    with _emit_lock:
        sys.stdout.write(json.dumps(obj, ensure_ascii=False) + "\n")
        sys.stdout.flush()


class StreamStretch:
    """Streaming WSOLA time-stretch (constant pitch) for CosyVoice2 streaming output.

    CosyVoice2 only honours `speed` in non-streaming mode; its streaming path ignores it.
    WSOLA overlap-add keeps streaming latency low while changing speed without shifting pitch.
    """

    def __init__(self, speed, frame=1024, delta=192):
        self.speed = float(speed)
        self.F = frame
        self.Hs = frame // 2
        self.delta = delta
        n = np.arange(self.F, dtype=np.float32)
        self.win = (0.5 - 0.5 * np.cos(2.0 * np.pi * n / self.F)).astype(np.float32)
        self.buf = np.zeros(0, dtype=np.float32)
        self.buf_start = 0
        self.pos = None
        self.ideal = None
        self.prev_second = None
        self.ola_tail = None

    def _seg(self, s_abs):
        i = s_abs - self.buf_start
        seg = self.buf[i:i + self.F]
        if seg.size < self.F:
            seg = np.concatenate([seg, np.zeros(self.F - seg.size, dtype=np.float32)])
        return seg

    def _next_frame(self, final):
        F, Hs, delta = self.F, self.Hs, self.delta
        buf_end = self.buf_start + self.buf.size
        target = self.buf_start if self.ideal is None else self.ideal + int(round(Hs * self.speed))
        if not final:
            s_lo, s_hi = max(self.buf_start, target - delta), target + delta
            if buf_end < s_hi + F:
                return None
        else:
            s_lo = max(self.buf_start, target - delta)
            s_hi = min(target + delta, buf_end)
            if s_hi < s_lo:
                return None
        if self.prev_second is None or s_hi <= s_lo:
            s = max(self.buf_start, min(target, s_hi))
        else:
            starts = np.arange(s_lo, s_hi + 1)
            offs = starts - self.buf_start
            idx = offs[:, None] + np.arange(Hs, dtype=np.int64)[None, :]
            cand = np.zeros((starts.size, Hs), dtype=np.float32)
            ok = idx < self.buf.size
            if ok.any():
                cand[ok] = self.buf[idx[ok]]
            dots = (cand @ self.prev_second).astype(np.float64)
            span = float(dots.max() - dots.min())
            if span > 0.0:
                # slight preference for candidates closest to the ideal grid keeps tempo exact
                dots -= (np.abs(starts - target) / max(1, delta)) * span * 0.05
            s = int(starts[int(np.argmax(dots))])
        seg = self._seg(s)
        win = seg * self.win
        first = win[:Hs]
        if self.ola_tail is not None:
            first = first + self.ola_tail
        self.ola_tail = win[Hs:].copy()
        self.prev_second = seg[Hs:].copy()
        self.pos = s
        self.ideal = target
        if s - self.buf_start > 4 * F:
            drop = (s - self.buf_start) - F
            self.buf = self.buf[drop:]
            self.buf_start += drop
        return first

    def push(self, x):
        self.buf = np.concatenate([self.buf, np.asarray(x, dtype=np.float32)])
        outs = []
        while True:
            fr = self._next_frame(False)
            if fr is None:
                break
            outs.append(fr)
        return np.concatenate(outs) if outs else np.zeros(0, dtype=np.float32)

    def flush(self):
        outs = []
        guard = 0
        while guard < 100000:
            guard += 1
            if self.ideal is not None and self.ideal + self.Hs >= self.buf_start + self.buf.size:
                break
            fr = self._next_frame(True)
            if fr is None:
                break
            outs.append(fr)
        if self.ola_tail is not None:
            outs.append(self.ola_tail)
            self.ola_tail = None
        return np.concatenate(outs) if outs else np.zeros(0, dtype=np.float32)


def split_text(text, max_len=None):
    """Split text into sentence-ish chunks so streaming starts early and stays bounded."""
    text = re.sub(r"\s+", " ", (text or "").strip())
    if not text:
        return []
    if max_len is None:
        ascii_ratio = sum(1 for c in text if ord(c) < 128) / max(1, len(text))
        max_len = 110 if ascii_ratio > 0.85 else 54
    parts = re.split(r"(?<=[。！？!?；;\n])", text)
    chunks = []
    buf = ""
    for part in parts:
        part = part.strip()
        if not part:
            continue
        if len(part) <= max_len:
            if len(buf) + len(part) <= max_len:
                buf += part
            else:
                if buf:
                    chunks.append(buf)
                buf = part
            continue
        if buf:
            chunks.append(buf)
            buf = ""
        sub = re.split(r"(?<=[，,、：:])", part)
        sbuf = ""
        for s in sub:
            if len(sbuf) + len(s) <= max_len:
                sbuf += s
            else:
                if sbuf:
                    chunks.append(sbuf)
                sbuf = s
        if sbuf:
            while len(sbuf) > max_len:
                cut = sbuf[:max_len]
                # prefer cutting at a space for latin text
                sp = cut.rfind(" ")
                if sp > max_len // 2:
                    cut = sbuf[:sp]
                chunks.append(cut.strip())
                sbuf = sbuf[len(cut):].lstrip()
            if sbuf.strip():
                chunks.append(sbuf.strip())
    if buf.strip():
        chunks.append(buf.strip())
    return [c for c in chunks if c]


def main():
    sys.stdout.reconfigure(encoding="utf-8", newline="\n")
    sys.stderr.reconfigure(encoding="utf-8", errors="replace")

    ap = argparse.ArgumentParser()
    ap.add_argument("--model", required=True)
    ap.add_argument("--engine", default="cosyvoice2", choices=["cosyvoice2", "kokoro"])
    ap.add_argument("--cosyvoice-root", default=None)
    ap.add_argument("--prompt-wav", default=None)
    ap.add_argument("--prompt-text", default="希望你以后能够做的比我还好呦。")
    ap.add_argument("--fp16", action="store_true")
    args = ap.parse_args()

    engine_name = args.engine
    root = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
    cv_root = args.cosyvoice_root or os.path.join(root, "tts", "CosyVoice")
    prompt_wav = args.prompt_wav or os.path.join(cv_root, "asset", "zero_shot_prompt.wav")
    torch = None
    engine = None
    kokoro_pipe = None
    kokoro_voices_dir = os.path.join(args.model, "voices")
    sample_rate = 24000

    if engine_name == "cosyvoice2":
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
    else:
        try:
            import torch
            from kokoro import KModel, KPipeline
        except Exception as e:  # noqa: BLE001
            emit({"type": "fatal", "error": f"导入 Kokoro 依赖失败：{e}"})
            return

    # ---- request reader thread -------------------------------------------------
    pending = {}
    cond = threading.Condition()
    state = {"quit": False, "newest": None, "paused": False}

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
                    state["paused"] = False
                    cond.notify()
            elif t == "pause":
                with cond:
                    state["paused"] = True
                    cond.notify()
            elif t == "resume":
                with cond:
                    state["paused"] = False
                    cond.notify()
            elif t == "cancel":
                with cond:
                    pending.clear()
                    state["newest"] = -1
                    state["paused"] = False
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
        if engine_name == "cosyvoice2":
            engine = CosyVoice2(args.model, load_jit=False, load_trt=False, load_vllm=False, fp16=bool(args.fp16))
            if args.prompt_text:
                engine.add_zero_shot_spk(args.prompt_text, prompt_wav, "default")
            sample_rate = int(engine.sample_rate)
            device_label = "cuda:0" if torch.cuda.is_available() else "cpu"
        else:
            config_path = os.path.join(args.model, "config.json")
            model_path = os.path.join(args.model, "kokoro-v1_1-zh.pth")
            if not os.path.isfile(model_path):
                cands = sorted(f for f in os.listdir(args.model) if f.endswith(".pth"))
                if not cands:
                    raise RuntimeError("未找到 Kokoro 权重文件 kokoro-v1_1-zh.pth")
                model_path = os.path.join(args.model, cands[0])
            device = "cuda" if torch.cuda.is_available() else "cpu"
            import contextlib
            # keep stdout clean for the JSON-lines protocol: library banners go to stderr
            with contextlib.redirect_stdout(sys.stderr):
                kmodel = KModel(repo_id=args.model, config=config_path, model=model_path).to(device).eval()
                en_callable = None
                try:
                    from misaki import espeak
                    en_g2p = espeak.EspeakG2P(language="en-us")
                    en_callable = lambda t: en_g2p(t)[0]  # noqa: E731
                except Exception:  # noqa: BLE001
                    en_callable = None
                kokoro_pipe = KPipeline(lang_code="z", repo_id=args.model, model=kmodel, en_callable=en_callable)
            sample_rate = 24000
            device_label = device
    except Exception as e:  # noqa: BLE001
        import traceback
        traceback.print_exc()
        emit({"type": "fatal", "error": f"加载语音模型失败：{e}"})
        return
    emit({
        "type": "ready",
        "engine": engine_name,
        "model": args.model,
        "device": device_label,
        "load_s": round(time.time() - t0, 2),
        "sample_rate": int(sample_rate),
    })

    ref_spk_cache = {}
    ref_errors = {}

    def validate_ref_wav(path):
        if path in ref_errors:
            raise RuntimeError(ref_errors[path])
        if not os.path.isfile(path):
            ref_errors[path] = "参考音频文件不存在"
            raise RuntimeError(ref_errors[path])
        try:
            import soundfile as sf
            info = sf.info(path)
            dur = info.frames / max(1, info.samplerate)
            if info.samplerate < 16000:
                raise RuntimeError(f"采样率为 {info.samplerate} Hz，需 ≥ 16 kHz")
            if dur > 30.0:
                raise RuntimeError(f"时长为 {dur:.1f} 秒，需 ≤ 30 秒")
            if dur < 1.0:
                raise RuntimeError(f"时长为 {dur:.1f} 秒，参考音频太短（建议 6–20 秒）")
        except RuntimeError as e:
            ref_errors[path] = f"参考音频不可用：{e}"
            raise RuntimeError(ref_errors[path]) from None
        except Exception as e:  # noqa: BLE001
            ref_errors[path] = f"参考音频需为 wav / flac / ogg / mp3 格式且可读取：{e}"
            raise RuntimeError(ref_errors[path]) from None

    def resolve_kokoro_voice(voice_id):
        name = os.path.basename((voice_id or "").strip() or "zf_001")
        if not name.endswith(".pt"):
            name += ".pt"
        path = os.path.join(kokoro_voices_dir, name)
        if os.path.isfile(path):
            return path
        if os.path.isdir(kokoro_voices_dir):
            pts = sorted(f for f in os.listdir(kokoro_voices_dir) if f.endswith(".pt"))
            if pts:
                return os.path.join(kokoro_voices_dir, pts[0])
        raise RuntimeError("未找到 Kokoro 发音人文件（voices/*.pt），请重新下载模型")

    # ---- job loop --------------------------------------------------------------
    def wait_if_paused(mid):
        """Block while paused, preserving the active generator at its exact yield point."""
        with cond:
            while state["paused"] and state["newest"] == mid and not state["quit"]:
                cond.wait()
            return state["newest"] != mid or state["quit"]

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
        speed = min(2.0, max(0.5, speed))
        instruct = (req.get("style") or "").strip()
        voice_id = (req.get("voice") or "").strip()
        ref_wav = (req.get("ref_wav") or "").strip()
        ref_text = (req.get("ref_text") or "").strip()
        if engine_name != "cosyvoice2":
            ref_wav = ""
            ref_text = ""
        mid = int(req.get("id", mid))
        chunks_text = split_text(text)
        if not text or not chunks_text:
            emit({"type": "done", "id": mid, "chunks": 0, "sentences": 0, "elapsed_ms": 0, "audio_s": 0.0})
            continue
        if ref_wav:
            try:
                validate_ref_wav(ref_wav)
            except Exception as e:  # noqa: BLE001
                emit({"type": "error", "id": mid, "error": str(e)})
                continue
            instruct = ""
        elif instruct and "<|endofprompt|>" not in instruct:
            instruct = instruct.rstrip() + "<|endofprompt|>"

        t1 = time.time()
        n = 0
        dur = 0.0
        first_ms = None
        cancelled = False

        def emit_audio(arr):
            nonlocal n, dur, first_ms
            if arr.size == 0:
                return
            n += 1
            dur += len(arr) / sample_rate
            if first_ms is None:
                first_ms = round((time.time() - t1) * 1000)
            emit({
                "type": "audio",
                "id": mid,
                "chunk": n,
                "sample_rate": int(sample_rate),
                "pcm_f32_b64": base64.b64encode(arr.tobytes()).decode("ascii"),
            })

        for chunk_text in chunks_text:
            if wait_if_paused(mid):
                cancelled = True
                break
            if engine_name == "kokoro":
                try:
                    vpath = resolve_kokoro_voice(voice_id)
                    for res in kokoro_pipe(chunk_text, voice=vpath, speed=speed):
                        if wait_if_paused(mid):
                            cancelled = True
                            break
                        audio = res.audio
                        if audio is None:
                            continue
                        arr = audio.detach().cpu().numpy().reshape(-1).astype("float32")
                        emit_audio(arr)
                except Exception as e:  # noqa: BLE001
                    import traceback
                    traceback.print_exc()
                    emit({"type": "error", "id": mid, "error": str(e)})
                    cancelled = True
                    break
                if cancelled:
                    break
                continue

            gen = None
            stretch = StreamStretch(speed) if abs(speed - 1.0) > 0.01 else None
            try:
                set_all_random_seed(0)
                if ref_wav:
                    if ref_text:
                        key = (ref_wav, ref_text)
                        spk_id = ref_spk_cache.get(key)
                        if spk_id is None:
                            spk_id = f"user_{len(ref_spk_cache) + 1}"
                            engine.add_zero_shot_spk(ref_text, ref_wav, spk_id)
                            ref_spk_cache[key] = spk_id
                        gen = engine.inference_zero_shot(
                            tts_text=chunk_text,
                            prompt_text="",
                            prompt_wav="",
                            zero_shot_spk_id=spk_id,
                            stream=True,
                            speed=speed,
                        )
                    else:
                        gen = engine.inference_cross_lingual(
                            tts_text=chunk_text,
                            prompt_wav=ref_wav,
                            stream=True,
                            speed=speed,
                        )
                elif instruct:
                    gen = engine.inference_instruct2(
                        tts_text=chunk_text,
                        instruct_text=instruct,
                        prompt_wav=prompt_wav,
                        stream=True,
                        speed=speed,
                    )
                else:
                    gen = engine.inference_zero_shot(
                        tts_text=chunk_text,
                        prompt_text="",
                        prompt_wav="",
                        zero_shot_spk_id="default",
                        stream=True,
                        speed=speed,
                    )
                for out in gen:
                    if wait_if_paused(mid):
                        cancelled = True
                        break
                    wav = out["tts_speech"]
                    arr = wav.detach().cpu().numpy().reshape(-1).astype("float32") if hasattr(wav, "detach") else wav.reshape(-1).astype("float32")
                    if stretch is not None and arr.size:
                        arr = stretch.push(arr)
                    emit_audio(arr)
            except Exception as e:  # noqa: BLE001
                import traceback
                traceback.print_exc()
                emit({"type": "error", "id": mid, "error": str(e)})
                cancelled = True
                break
            finally:
                if gen is not None:
                    try:
                        gen.close()
                    except Exception:
                        pass
            if cancelled:
                break
            if stretch is not None:
                if wait_if_paused(mid):
                    cancelled = True
                    break
                emit_audio(stretch.flush())
        if not cancelled:
            emit({
                "type": "done",
                "id": mid,
                "chunks": n,
                "sentences": len(chunks_text),
                "elapsed_ms": round((time.time() - t1) * 1000),
                "audio_s": round(dur, 2),
                "first_ms": first_ms,
            })

    emit({"type": "bye"})


if __name__ == "__main__":
    main()
