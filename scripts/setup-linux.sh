#!/usr/bin/env bash
# Set up the Linux Python environment for Voice local dictation.
# Usage: bash scripts/setup-linux.sh [--with-kokoro]
#   Creates <app>/.venv with model download tools + qwen-asr (+ CUDA PyTorch when nvidia-smi exists).
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
WITH_KOKORO=0
while [ "$#" -gt 0 ]; do
    case "$1" in
        --with-kokoro|--with-read-aloud) WITH_KOKORO=1 ;;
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

PY="${PYTHON:-python3}"
if ! command -v "$PY" >/dev/null 2>&1; then
    echo "需要 Python 3.10+（未找到 $PY）。请先安装 python3 后重试。" >&2
    exit 1
fi

VENV="$ROOT/.venv"
VPY="$VENV/bin/python"
if [ ! -x "$VPY" ]; then
    echo "[Voice] 创建 .venv …"
    "$PY" -m venv --system-site-packages "$VENV"
fi
"$VPY" -m pip install -U pip
"$VPY" -m pip install -U requests huggingface_hub modelscope

if command -v nvidia-smi >/dev/null 2>&1; then
    echo "[Voice] 检测到 NVIDIA GPU，安装 CUDA 11.8 版 PyTorch …"
    "$VPY" -m pip install -U torch==2.7.0 torchaudio==2.7.0 --index-url https://download.pytorch.org/whl/cu118
fi
"$VPY" -m pip install -U qwen-asr

if [ "$WITH_KOKORO" = "1" ]; then
    echo "[Voice] 安装 Kokoro 朗读依赖 …"
    "$VPY" -m pip install -U transformers==4.57.6
    "$VPY" -m pip install --no-deps kokoro==0.9.4 misaki==0.9.4
    "$VPY" -m pip install -U cn2an jieba ordered-set pypinyin pypinyin-dict loguru addict num2words espeakng-loader phonemizer-fork spacy
fi

"$VPY" -c "import torch; print('torch', torch.__version__, 'cuda', torch.cuda.is_available())"
echo "[Voice] Linux Python 环境已就绪：$VENV"
echo "模型下载：$VPY $SCRIPT_DIR/model_download.py --models-dir $ROOT/models --preset qwen3-asr-1.7b --source modelscope"
