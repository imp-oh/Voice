# One-shot Windows setup for Voice Studio: Python sidecars + local models.
# Paths are resolved from this script's own folder, so it works from any cwd
# (and on a machine with no Python: a portable Python runtime is installed automatically).
#   .\scripts\setup.ps1                       # ASR 1.7B + runtime
#   .\scripts\setup.ps1 -AsrModel 0.6B        # smaller/faster ASR
#   .\scripts\setup.ps1 -WithReadAloud        # also CosyVoice2 + Kokoro read-aloud runtime/models
#   .\scripts\setup.ps1 -SkipModels           # only create the Python environments
param(
    [string]$Root = (Split-Path -Parent $PSScriptRoot),
    [ValidateSet("1.7B", "0.6B")][string]$AsrModel = "1.7B",
    [switch]$WithReadAloud,
    [switch]$SkipModels
)
$ErrorActionPreference = "Stop"
$Root = [System.IO.Path]::GetFullPath($Root)
$bootstrap = Join-Path $PSScriptRoot "bootstrap_env.ps1"
$venv = Join-Path $Root ".venv"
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

$py = $null
if (Test-Path $venvPy) {
    $py = $venvPy
} else {
    $sys = Get-SystemPython
    if ($sys) {
        Write-Host "[voice-studio] 创建 .venv …"
        & $sys -m venv --system-site-packages $venv
        if ($LASTEXITCODE -ne 0) { throw "创建 .venv 失败（$sys）" }
        $py = $venvPy
    } else {
        # No usable system Python: install the portable runtime + ASR deps directly.
        Write-Host "[voice-studio] 未检测到系统 Python，安装便携 Python 运行环境 …"
        & powershell -NoProfile -ExecutionPolicy Bypass -File $bootstrap -Root $Root -Component asr
        if ($LASTEXITCODE -ne 0 -or -not (Test-Path $runtimePy)) {
            throw "便携 Python 运行环境安装失败，请查看上方输出后重试"
        }
        $py = $runtimePy
    }
}

if ($py -ne $runtimePy) {
    & $py -m pip install -q -U qwen-asr modelscope huggingface_hub
    if ($LASTEXITCODE -ne 0) { throw "pip 安装 qwen-asr / modelscope 失败" }
}
& $py -c "import torch; print('torch', torch.__version__, 'cuda', torch.cuda.is_available())"

$dl = Join-Path $Root "scripts\model_download.py"
$models = Join-Path $Root "models"
if (-not $SkipModels) {
    $preset = if ($AsrModel -eq "0.6B") { "qwen3-asr-0.6b" } else { "qwen3-asr-1.7b" }
    & $py $dl --models-dir $models --preset $preset --source modelscope | Out-Null
    if ($LASTEXITCODE -ne 0) { throw "ASR 模型下载失败：$preset" }
}

if ($WithReadAloud) {
    & (Join-Path $PSScriptRoot "setup-tts.ps1") -Root $Root -SkipModel:$SkipModels
    if ($LASTEXITCODE -ne 0) { throw "朗读运行环境安装失败" }
    if (-not $SkipModels) {
        & $py $dl --models-dir $models --preset kokoro-82m-zh --source modelscope | Out-Null
        if ($LASTEXITCODE -ne 0) { throw "Kokoro 模型下载失败" }
    }
}
Write-Output "Voice Studio setup complete. Start with: $(Join-Path $Root 'Start.bat')"
