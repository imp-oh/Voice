# -*- coding: utf-8 -*-
"""Download ASR / TTS models from ModelScope or HuggingFace into <app>/models.

Invoked by the Voice Studio GUI (always with absolute paths) and usable from the CLI.
Without --models-dir the target defaults to the models/ folder next to the scripts/
directory (i.e. the app folder), independent of the current working directory.
Progress is reported as JSON lines on stdout; library banners / tqdm output go to stderr.

Examples:
  python scripts/model_download.py --preset kokoro-82m-zh --source modelscope
  python scripts/model_download.py --preset qwen3-asr-0.6b --source huggingface
  python scripts/model_download.py --url https://www.modelscope.cn/models/Qwen/Qwen3-ASR-0.6B
  python scripts/model_download.py --url https://example.com/some-model.zip
"""
import argparse
import json
import os
import re
import shutil
import sys
import tarfile
import threading
import time
import urllib.parse
import zipfile

REAL_OUT = sys.stdout
_emit_lock = threading.Lock()


def emit(obj):
    with _emit_lock:
        REAL_OUT.write(json.dumps(obj, ensure_ascii=False) + "\n")
        REAL_OUT.flush()


KOKORO_VOICES = [
    "voices/zf_001.pt", "voices/zf_002.pt", "voices/zf_003.pt", "voices/zf_004.pt",
    "voices/zm_009.pt", "voices/zm_010.pt", "voices/zm_011.pt", "voices/zm_012.pt",
]

PRESETS = {
    "qwen3-asr-1.7b": {
        "title": "Qwen3-ASR-1.7B",
        "kind": "asr",
        "target": "Qwen3-ASR-1.7B",
        "modelscope": "Qwen/Qwen3-ASR-1.7B",
        "huggingface": "Qwen/Qwen3-ASR-1.7B",
    },
    "qwen3-asr-0.6b": {
        "title": "Qwen3-ASR-0.6B",
        "kind": "asr",
        "target": "Qwen3-ASR-0.6B",
        "modelscope": "Qwen/Qwen3-ASR-0.6B",
        "huggingface": "Qwen/Qwen3-ASR-0.6B",
    },
    "cosyvoice2-0.5b": {
        "title": "CosyVoice2-0.5B",
        "kind": "tts",
        "target": "CosyVoice2-0.5B",
        "modelscope": "iic/CosyVoice2-0.5B",
        "huggingface": "FunAudioLLM/CosyVoice2-0.5B",
    },
    "kokoro-82m-zh": {
        "title": "Kokoro-82M-v1.1-zh",
        "kind": "tts",
        "target": "Kokoro-82M-v1.1-zh",
        "modelscope": "hexgrad/Kokoro-82M-v1.1-zh",
        "huggingface": "hexgrad/Kokoro-82M-v1.1-zh",
        "hf_allow": ["config.json", "configuration.json", "kokoro-v1_1-zh.pth", "voices/*.pt"],
        "extra_hf_files": KOKORO_VOICES,
    },
}

HF_PRIMARY = "https://huggingface.co"
HF_MIRROR = "https://hf-mirror.com"


class DirWatcher(threading.Thread):
    def __init__(self, root):
        super().__init__(daemon=True)
        self.root = root
        self.stop_evt = threading.Event()
        self.last = None

    def scan(self):
        total = 0
        files = 0
        try:
            for dp, _dn, fns in os.walk(self.root):
                for fn in fns:
                    try:
                        total += os.path.getsize(os.path.join(dp, fn))
                        files += 1
                    except OSError:
                        pass
        except OSError:
            pass
        return files, total

    def run(self):
        while not self.stop_evt.wait(0.5):
            cur = self.scan()
            if cur != self.last:
                self.last = cur
                emit({"type": "progress", "files": cur[0], "bytes": cur[1]})

    def stop(self):
        self.stop_evt.set()
        cur = self.scan()
        emit({"type": "progress", "files": cur[0], "bytes": cur[1]})


def url_reachable(url, timeout=5):
    try:
        import requests
        requests.get(url, timeout=timeout, allow_redirects=True)
        return True
    except Exception:  # noqa: BLE001
        return False


def choose_hf_endpoint(preferred=None):
    if preferred in (HF_PRIMARY, HF_MIRROR):
        return preferred
    env = os.environ.get("HF_ENDPOINT", "").rstrip("/")
    if env in (HF_PRIMARY, HF_MIRROR):
        return env
    if url_reachable(HF_PRIMARY):
        return HF_PRIMARY
    emit({"type": "status", "message": "HuggingFace 直连不可达，自动切换镜像 hf-mirror.com"})
    return HF_MIRROR


def download_modelscope(repo, target):
    from modelscope import snapshot_download
    emit({"type": "status", "message": f"ModelScope · {repo}"})
    snapshot_download(repo, local_dir=target)
    return target


def download_huggingface(repo, target, endpoint=None, allow=None):
    from huggingface_hub import snapshot_download
    ep = choose_hf_endpoint(endpoint)
    emit({"type": "status", "message": f"HuggingFace ({ep}) · {repo}"})
    os.environ["HF_ENDPOINT"] = ep
    try:
        snapshot_download(repo_id=repo, local_dir=target, endpoint=ep, allow_patterns=allow)
    except Exception as e:  # noqa: BLE001
        if ep != HF_MIRROR:
            emit({"type": "status", "message": f"HuggingFace 直连失败（{e}），改用镜像 hf-mirror.com"})
            os.environ["HF_ENDPOINT"] = HF_MIRROR
            snapshot_download(repo_id=repo, local_dir=target, endpoint=HF_MIRROR, allow_patterns=allow)
        else:
            raise
    return target


def fetch_url_to_file(url, dst, progress_cb=None):
    import requests
    tmp = dst + ".part"
    with requests.get(url, stream=True, timeout=60, headers={"User-Agent": "VoiceStudio/1.0"}) as r:
        r.raise_for_status()
        total = int(r.headers.get("Content-Length") or 0)
        done = 0
        with open(tmp, "wb") as f:
            for chunk in r.iter_content(chunk_size=1 << 18):
                if not chunk:
                    continue
                f.write(chunk)
                done += len(chunk)
                if progress_cb:
                    progress_cb(done, total)
    os.replace(tmp, dst)
    return dst


def safe_extract_zip(zf_path, target):
    with zipfile.ZipFile(zf_path) as zf:
        base = os.path.realpath(target)
        for info in zf.infolist():
            name = info.filename
            if name.endswith("/"):
                continue
            out = os.path.realpath(os.path.join(target, name))
            if not (out == base or out.startswith(base + os.sep)):
                raise RuntimeError(f"压缩包包含不安全路径：{name}")
            os.makedirs(os.path.dirname(out), exist_ok=True)
            with zf.open(info) as src, open(out, "wb") as dst:
                shutil.copyfileobj(src, dst)


def safe_extract_tar(tar_path, target):
    base = os.path.realpath(target)
    with tarfile.open(tar_path) as tf:
        for m in tf.getmembers():
            if not m.isfile():
                continue
            out = os.path.realpath(os.path.join(target, m.name))
            if not (out == base or out.startswith(base + os.sep)):
                raise RuntimeError(f"压缩包包含不安全路径：{m.name}")
            os.makedirs(os.path.dirname(out), exist_ok=True)
            src = tf.extractfile(m)
            if src is None:
                continue
            with src, open(out, "wb") as dst:
                shutil.copyfileobj(src, dst)


def download_direct(url, models_dir):
    import requests
    emit({"type": "status", "message": f"直链下载 · {url}"})
    dl_dir = os.path.join(models_dir, ".downloads")
    os.makedirs(dl_dir, exist_ok=True)
    with requests.get(url, stream=True, timeout=60, allow_redirects=True,
                      headers={"User-Agent": "VoiceStudio/1.0"}) as r:
        r.raise_for_status()
        fname = ""
        cd = r.headers.get("Content-Disposition", "")
        m = re.search(r'filename\*?=(?:UTF-8\'\')?"?([^";]+)"?', cd, re.I)
        if m:
            fname = urllib.parse.unquote(m.group(1))
        if not fname:
            fname = urllib.parse.unquote(os.path.basename(urllib.parse.urlparse(url).path))
        if not fname or "." not in fname:
            fname = "download.bin"
        fname = re.sub(r'[<>:"/\\|?*]', "_", fname)
        tmp = os.path.join(dl_dir, fname + ".part")
        final = os.path.join(dl_dir, fname)
        total = int(r.headers.get("Content-Length") or 0)
        done = 0
        last_emit = 0.0
        with open(tmp, "wb") as f:
            for chunk in r.iter_content(chunk_size=1 << 18):
                if not chunk:
                    continue
                f.write(chunk)
                done += len(chunk)
                now = time.time()
                if now - last_emit > 0.5:
                    last_emit = now
                    emit({"type": "progress", "files": 1, "bytes": done, "total": total})
        os.replace(tmp, final)

    low = fname.lower()
    stem = os.path.splitext(fname)[0]
    if stem.endswith(".tar"):
        stem = os.path.splitext(stem)[0]
    target = os.path.join(models_dir, stem)
    os.makedirs(target, exist_ok=True)
    if low.endswith(".zip"):
        emit({"type": "status", "message": "解压 zip…"})
        safe_extract_zip(final, target)
        os.remove(final)
    elif low.endswith((".tar", ".tar.gz", ".tgz", ".tar.bz2", ".tar.xz")):
        emit({"type": "status", "message": "解压归档…"})
        safe_extract_tar(final, target)
        os.remove(final)
    else:
        os.makedirs(target, exist_ok=True)
        moved = os.path.join(target, fname)
        shutil.move(final, moved)
    return target


def parse_url_to_source(url, default_source):
    u = (url or "").strip()
    if not u:
        raise RuntimeError("请输入下载地址或模型仓库名")
    if re.match(r"^[\w.\-]+/[\w.\-]+$", u):
        return default_source, u, None
    if u.lower().startswith("modelscope:"):
        return "modelscope", u.split(":", 1)[1], None
    if u.lower().startswith("hf:"):
        return "huggingface", u.split(":", 1)[1], None
    m = re.match(r"^https?://(?:www\.)?modelscope\.cn/models/([^/?#]+/[^/?#]+)", u, re.I)
    if m and "/resolve/" not in u and "/blob/" not in u:
        return "modelscope", m.group(1), None
    m = re.match(r"^https?://(?:www\.)?(huggingface\.co|hf-mirror\.com)/([^/?#]+/[^/?#]+)", u, re.I)
    if m and "/resolve/" not in u and "/blob/" not in u:
        host, repo = m.group(1).lower(), m.group(2)
        ep = HF_MIRROR if host == "hf-mirror.com" else None
        return "huggingface", repo, ep
    if re.match(r"^https?://", u, re.I):
        return "direct", u, None
    raise RuntimeError(f"无法识别的地址：{u}")


DEFAULT_MODELS_DIR = os.path.abspath(
    os.path.join(os.path.dirname(os.path.abspath(__file__)), os.pardir, "models")
)


def main():
    sys.stdout = sys.stderr
    ap = argparse.ArgumentParser()
    ap.add_argument("--models-dir", default=DEFAULT_MODELS_DIR)
    ap.add_argument("--preset", default=None)
    ap.add_argument("--source", default="modelscope", choices=["modelscope", "huggingface"])
    ap.add_argument("--url", default=None)
    args = ap.parse_args()

    os.environ.setdefault("HF_HUB_ETAG_TIMEOUT", "10")
    os.environ.setdefault("HF_HUB_DOWNLOAD_TIMEOUT", "60")
    os.environ.setdefault("PYTHONUTF8", "1")

    models_dir = os.path.abspath(args.models_dir)
    os.makedirs(models_dir, exist_ok=True)
    watcher = None
    try:
        if args.preset:
            spec = PRESETS.get(args.preset)
            if not spec:
                raise RuntimeError(f"未知的模型预设：{args.preset}")
            target = os.path.join(models_dir, spec["target"])
            os.makedirs(target, exist_ok=True)
            emit({"type": "start", "target": target, "preset": args.preset})
            watcher = DirWatcher(target)
            watcher.start()
            if args.source == "modelscope":
                repo = spec.get("modelscope") or spec["huggingface"]
                download_modelscope(repo, target)
                extras = spec.get("extra_hf_files") or []
                if extras:
                    missing = [f for f in extras if not os.path.isfile(os.path.join(target, f))]
                    if missing:
                        emit({"type": "status", "message": f"补充下载发音人文件（{len(missing)} 个）…"})
                        hf_repo = spec["huggingface"]
                        endpoints = [HF_MIRROR]
                        if url_reachable(HF_PRIMARY, timeout=4):
                            endpoints.insert(0, HF_PRIMARY)
                        for f in missing:
                            dst = os.path.join(target, f.replace("/", os.sep))
                            os.makedirs(os.path.dirname(dst), exist_ok=True)
                            ok = False
                            last_err = None
                            for ep in endpoints:
                                url = f"{ep}/{hf_repo}/resolve/main/{urllib.parse.quote(f)}"
                                try:
                                    fetch_url_to_file(url, dst)
                                    ok = True
                                    break
                                except Exception as e:  # noqa: BLE001
                                    last_err = e
                            if not ok:
                                raise RuntimeError(f"下载发音人 {f} 失败：{last_err}")
            else:
                repo = spec.get("huggingface") or spec["modelscope"]
                download_huggingface(repo, target, allow=spec.get("hf_allow"))
        else:
            source, repo_or_url, endpoint = parse_url_to_source(args.url, args.source)
            emit({"type": "start", "target": ""})
            if source == "direct":
                target = download_direct(repo_or_url, models_dir)
            else:
                name = repo_or_url.split("/")[-1]
                target = os.path.join(models_dir, name)
                os.makedirs(target, exist_ok=True)
                watcher = DirWatcher(target)
                watcher.start()
                if source == "modelscope":
                    download_modelscope(repo_or_url, target)
                else:
                    allow = None
                    if os.path.basename(target).lower().startswith("kokoro-82m"):
                        allow = PRESETS["kokoro-82m-zh"]["hf_allow"]
                    download_huggingface(repo_or_url, target, endpoint=endpoint, allow=allow)
        if watcher is not None:
            watcher.stop()
        emit({"type": "done", "target": target})
    except Exception as e:  # noqa: BLE001
        if watcher is not None:
            try:
                watcher.stop()
            except Exception:  # noqa: BLE001
                pass
        emit({"type": "error", "error": str(e)})


if __name__ == "__main__":
    main()
