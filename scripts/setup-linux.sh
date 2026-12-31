#!/usr/bin/env bash
# Set up the Linux Python environment for Voice.
# Usage: bash scripts/setup-linux.sh [--root DIR] [--component download|asr|tts|all] [--with-kokoro]
#   Creates <root>/.venv and installs the requested dependencies.
#   --component download  model download tools only (requests / huggingface_hub / modelscope)
#   --component asr       download tools + qwen-asr (+ CUDA PyTorch when nvidia-smi exists)
#   --component tts       download tools + Kokoro read-aloud deps (+ PyTorch)
#   --component all       everything above
# Default component is asr; --with-kokoro/--with-read-aloud keeps the old all-in-one behaviour.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
COMPONENT=""
WITH_KOKORO=0
while [ "$#" -gt 0 ]; do
    case "$1" in
        --with-kokoro|--with-read-aloud) WITH_KOKORO=1 ;;
        --component)
            shift
            if [ "$#" -eq 0 ]; then echo "--component requires download|asr|tts|all" >&2; exit 2; fi
            COMPONENT="$1"
            ;;
        --root)
            shift
            if [ "$#" -eq 0 ]; then echo "--root requires a directory" >&2; exit 2; fi
            mkdir -p "$1"
            ROOT="$(cd "$1" && pwd)"
            ;;
        *) echo "Unknown option: $1" >&2; exit 2 ;;
    esac
    shift
done

if [ -z "$COMPONENT" ]; then
    if [ "$WITH_KOKORO" = "1" ]; then COMPONENT="all"; else COMPONENT="asr"; fi
fi
WANT_ASR=0
WANT_TTS=0
case "$COMPONENT" in
    download) WANT_ASR=0; WANT_TTS=0 ;;
    asr) WANT_ASR=1; WANT_TTS=0 ;;
    tts) WANT_ASR=0; WANT_TTS=1 ;;
    all) WANT_ASR=1; WANT_TTS=1 ;;
    *) echo "Unknown component: $COMPONENT (expected download|asr|tts|all)" >&2; exit 2 ;;
esac
if [ "$WITH_KOKORO" = "1" ]; then WANT_TTS=1; fi

PY="${PYTHON:-python3}"
if ! command -v "$PY" >/dev/null 2>&1; then
    echo "需要 Python 3.10+（未找到 $PY）。请先安装 python3（含 python3-venv）后重试。" >&2
    exit 1
fi
if ! "$PY" -c 'import sys; sys.exit(0 if sys.version_info >= (3, 10) else 1)'; then
    echo "需要 Python 3.10+，当前为 $("$PY" --version 2>&1)。请升级 python3 后重试。" >&2
    exit 1
fi
echo "[Voice] Python：$("$PY" --version 2>&1)（$(uname -sm 2>/dev/null || echo unknown)）"

VENV="$ROOT/.venv"
VPY="$VENV/bin/python"
if [ ! -x "$VPY" ]; then
    echo "[Voice] 创建 .venv 虚拟环境 …"
    "$PY" -m venv --system-site-packages "$VENV"
fi
echo "[Voice] 更新 pip 与模型下载依赖 …"
"$VPY" -m pip install -U pip
"$VPY" -m pip install -U requests huggingface_hub modelscope
echo "[Voice] 模型下载依赖已就绪"

HAS_NVIDIA=0
if command -v nvidia-smi >/dev/null 2>&1; then HAS_NVIDIA=1; fi

TORCH_INSTALLED=0
install_torch() {
    if [ "$TORCH_INSTALLED" = "1" ]; then return 0; fi
    if [ "$1" = "cuda" ]; then
        echo "[Voice] 安装 CUDA 版 PyTorch（优先 CUDA 11.8 / torch 2.7.0）…"
        if "$VPY" -m pip install -U torch==2.7.0 torchaudio==2.7.0 --index-url https://download.pytorch.org/whl/cu118; then
            TORCH_INSTALLED=1
            return 0
        fi
        echo "[Voice] CUDA 11.8 / torch 2.7.0 不可用，尝试 CUDA 12.8 版新版 PyTorch …" >&2
        if "$VPY" -m pip install -U torch torchaudio --index-url https://download.pytorch.org/whl/cu128; then
            TORCH_INSTALLED=1
            return 0
        fi
    else
        echo "[Voice] 安装 CPU 版 PyTorch（优先 torch 2.7.0）…"
        if "$VPY" -m pip install -U torch==2.7.0 torchaudio==2.7.0 --index-url https://download.pytorch.org/whl/cpu; then
            TORCH_INSTALLED=1
            return 0
        fi
        echo "[Voice] CPU 版 torch 2.7.0 不可用，尝试当前 Python 可用的最新 CPU 版 PyTorch …" >&2
        if "$VPY" -m pip install -U torch torchaudio --index-url https://download.pytorch.org/whl/cpu; then
            TORCH_INSTALLED=1
            return 0
        fi
    fi
    echo "[Voice] 从 PyPI 安装最新 PyTorch …" >&2
    if "$VPY" -m pip install -U torch torchaudio; then
        TORCH_INSTALLED=1
        return 0
    fi
    echo "[Voice] torchaudio 未能安装，改为只安装 torch …" >&2
    "$VPY" -m pip install -U torch
    TORCH_INSTALLED=1
}

if [ "$WANT_ASR" = "1" ]; then
    if [ "$HAS_NVIDIA" = "1" ]; then
        install_torch cuda
    fi
    echo "[Voice] 安装听写依赖 qwen-asr …"
    "$VPY" -m pip install -U qwen-asr
    echo "[Voice] 听写依赖已就绪"
fi

if [ "$WANT_TTS" = "1" ]; then
    if [ "$HAS_NVIDIA" = "1" ]; then
        install_torch cuda
    else
        install_torch cpu
    fi
    echo "[Voice] 安装 Kokoro 朗读依赖 …"
    "$VPY" -m pip install -U transformers==4.57.6
    "$VPY" -m pip install --no-deps kokoro==0.9.4 misaki==0.9.4
    "$VPY" -m pip install -U cn2an jieba ordered-set pypinyin pypinyin-dict loguru addict num2words espeakng-loader phonemizer-fork spacy
    echo "[Voice] 朗读依赖已就绪"
fi

if [ "$WANT_ASR" = "1" ] || [ "$WANT_TTS" = "1" ]; then
    "$VPY" -c "import torch; print('torch', torch.__version__, 'cuda', torch.cuda.is_available())"
else
    "$VPY" -c "import requests, huggingface_hub, modelscope; print('download tools ok')"
fi
echo "[Voice] Linux Python 环境已就绪：$VENV"
echo "模型下载：$VPY $SCRIPT_DIR/model_download.py --models-dir $ROOT/models --preset qwen3-asr-1.7b --source modelscope"
