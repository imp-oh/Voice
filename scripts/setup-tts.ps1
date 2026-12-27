# Sets up the CosyVoice2 read-aloud component (one-time, Windows + NVIDIA GPU):
#   1) clones the CosyVoice repo (with Matcha-TTS submodule) into tts/CosyVoice
#   2) creates .venv-tts with the inference dependencies (keeps transformers pinned to 4.51.3)
#   3) downloads the CosyVoice2-0.5B weights into models/CosyVoice2-0.5B
# All paths are resolved from this script's folder; on a machine without Python a
# portable Python runtime is installed automatically first.
param(
    [string]$Root = (Split-Path -Parent $PSScriptRoot),
    [switch]$SkipModel
)
$ErrorActionPreference = "Stop"
$Root = [System.IO.Path]::GetFullPath($Root)
$bootstrap = Join-Path $PSScriptRoot "bootstrap_env.ps1"
$venv = Join-Path $Root ".venv-tts"
$venvPy = Join-Path $venv "Scripts\python.exe"
$runtimePy = Join-Path $Root "runtime\python\python.exe"

function Get-SystemPython {
    $cmd = Get-Command python -ErrorAction SilentlyContinue
    if (-not $cmd) { return $null }
    $old = $ErrorActionPreference
    $ErrorActionPreference = "Continue"
    & $cmd.Source -c "import venv" *> $null
    $code = $LASTEXITCODE
    $ErrorActionPreference = $old
    if ($code -eq 0) { return $cmd.Source }
    return $null
}

$cv = Join-Path $Root "tts\CosyVoice"
if (-not (Test-Path (Join-Path $cv "cosyvoice\cli\cosyvoice.py"))) {
    if (-not (Get-Command git -ErrorAction SilentlyContinue)) {
        throw "朗读环境需要 Git 来获取 CosyVoice 源码，请先安装 Git for Windows 后重试"
    }
    New-Item -ItemType Directory -Force -Path (Join-Path $Root "tts") | Out-Null
    git clone --depth 1 https://github.com/FunAudioLLM/CosyVoice.git $cv
    if ($LASTEXITCODE -ne 0) { throw "git clone CosyVoice 失败" }
}
if (-not (Test-Path (Join-Path $cv "third_party\Matcha-TTS\matcha"))) {
    git -C $cv submodule update --init --recursive --depth 1
    if ($LASTEXITCODE -ne 0) { throw "拉取 Matcha-TTS 子模块失败" }
}

if (-not (Test-Path $venvPy)) {
    $basePy = Get-SystemPython
    if (-not $basePy) {
        if (-not (Test-Path $runtimePy)) {
            Write-Host "[voice-studio] 未检测到系统 Python，安装便携 Python 运行环境 …"
            & powershell -NoProfile -ExecutionPolicy Bypass -File $bootstrap -Root $Root -Component download
            if ($LASTEXITCODE -ne 0 -or -not (Test-Path $runtimePy)) { throw "便携 Python 运行环境安装失败" }
        }
        $basePy = $runtimePy
    }
    & $basePy -m venv --system-site-packages $venv
    if ($LASTEXITCODE -ne 0 -or -not (Test-Path $venvPy)) { throw "创建 .venv-tts 失败（$basePy）" }
}
$py = $venvPy
& $py -m pip install -q torch==2.7.0 torchaudio==2.7.0 --index-url https://download.pytorch.org/whl/cu118
if ($LASTEXITCODE -ne 0) { throw "安装 PyTorch CUDA 11.8 失败" }
& $py -m pip install -q librosa soundfile hyperpyyaml omegaconf inflect x-transformers wetext openai-whisper
if ($LASTEXITCODE -ne 0) { throw "安装朗读基础依赖失败" }
& $py -m pip install -q conformer==0.3.2
& $py -m pip install -q --no-deps diffusers==0.29.0 hydra-core==1.3.2 lightning==2.2.4 lightning-utilities torchmetrics gdown matplotlib rich wget
& $py -m pip install -q pyworld==0.3.4

# lightweight Kokoro-82M engine (same venv; --no-deps for kokoro/misaki so torch/transformers stay untouched)
& $py -m pip install -q --no-deps kokoro==0.9.4 misaki==0.9.4
& $py -m pip install -q cn2an jieba ordered-set pypinyin pypinyin-dict loguru addict num2words espeakng-loader phonemizer-fork spacy

# some dependency installs may pull a CPU torch; force the CUDA one back and keep transformers pinned
& $py -m pip uninstall -y -q torch torchvision torchaudio 2>$null
& $py -m pip install -q torch==2.7.0 torchaudio==2.7.0 --index-url https://download.pytorch.org/whl/cu118
if ($LASTEXITCODE -ne 0) { throw "恢复 PyTorch CUDA 11.8 失败" }
& $py -m pip install -q --no-deps transformers==4.51.3 tokenizers==0.21.4
& $py -c "import torch, torchaudio, transformers; print('torch', torch.__version__, 'cuda', torch.cuda.is_available(), 'transformers', transformers.__version__)"
if ($LASTEXITCODE -ne 0) { throw "朗读运行时导入检查失败" }

if (-not $SkipModel) {
    # downloads via the shared helper (also fills Kokoro's Chinese speaker voices from the HF mirror)
    & $py (Join-Path $Root "scripts\model_download.py") --models-dir (Join-Path $Root "models") --preset cosyvoice2-0.5b --source modelscope | Out-Null
    if ($LASTEXITCODE -ne 0) { throw "CosyVoice2 模型下载失败" }
    & $py (Join-Path $Root "scripts\model_download.py") --models-dir (Join-Path $Root "models") --preset kokoro-82m-zh --source modelscope | Out-Null
    if ($LASTEXITCODE -ne 0) { throw "Kokoro 模型下载失败" }
}
Write-Output "Read-aloud runtimes ready (CosyVoice2-0.5B + Kokoro-82M)."
