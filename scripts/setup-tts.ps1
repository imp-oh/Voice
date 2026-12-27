# Sets up the CosyVoice2 read-aloud component (one-time, Windows + NVIDIA GPU):
#   1) clones the CosyVoice repo (with Matcha-TTS submodule) into tts/CosyVoice
#   2) creates .venv-tts with the inference dependencies (keeps transformers pinned to 4.51.3)
#   3) downloads the CosyVoice2-0.5B weights into models/CosyVoice2-0.5B
param(
    [string]$Root = (Split-Path -Parent $PSScriptRoot),
    [switch]$SkipModel
)
$ErrorActionPreference = "Stop"

$cv = Join-Path $Root "tts\CosyVoice"
if (-not (Test-Path (Join-Path $cv "cosyvoice\cli\cosyvoice.py"))) {
    New-Item -ItemType Directory -Force -Path (Join-Path $Root "tts") | Out-Null
    git clone --depth 1 https://github.com/FunAudioLLM/CosyVoice.git $cv
}
if (-not (Test-Path (Join-Path $cv "third_party\Matcha-TTS\matcha"))) {
    git -C $cv submodule update --init --recursive --depth 1
}

$venv = Join-Path $Root ".venv-tts"
if (-not (Test-Path (Join-Path $venv "Scripts\python.exe"))) {
    python -m venv --system-site-packages $venv
}
$py = Join-Path $venv "Scripts\python.exe"
& $py -m pip install -q torchaudio==2.7.0 --index-url https://download.pytorch.org/whl/cu118 --no-deps
& $py -m pip install -q librosa soundfile hyperpyyaml omegaconf inflect x-transformers wetext openai-whisper
& $py -m pip install -q conformer==0.3.2
& $py -m pip install -q --no-deps diffusers==0.29.0 hydra-core==1.3.2 lightning==2.2.4 lightning-utilities torchmetrics gdown matplotlib rich wget
& $py -m pip install -q pyworld==0.3.4

# some dependency installs may pull a CPU torch; force the CUDA one back and keep transformers pinned
& $py -m pip uninstall -y -q torch torchvision torchaudio 2>$null
& $py -m pip install -q torchaudio==2.7.0 --index-url https://download.pytorch.org/whl/cu118 --no-deps
& $py -m pip install -q --no-deps transformers==4.51.3 tokenizers==0.21.4
& $py -c "import torch, torchaudio, transformers; print('torch', torch.__version__, 'cuda', torch.cuda.is_available(), 'transformers', transformers.__version__)"

if (-not $SkipModel) {
    modelscope download --model iic/CosyVoice2-0.5B --local_dir (Join-Path $Root "models\CosyVoice2-0.5B") `
        cosyvoice2.yaml llm.pt flow.pt hift.pt speech_tokenizer_v2.onnx campplus.onnx "CosyVoice-BlankEN/*"
}
Write-Output "CosyVoice2 read-aloud ready."
