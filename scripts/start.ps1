param(
    [switch]$Release,
    [Parameter(ValueFromRemainingArguments = $true)]
    [string[]]$AppArgs
)
$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
$py = Join-Path $root ".venv\Scripts\python.exe"
$modelConfig = Join-Path $root "models\Qwen3-ASR-1.7B\config.json"

if (-not (Test-Path $py)) {
    Write-Host "[voice-studio] 缺少 Python 环境：$py"
    Write-Host "请先在项目根目录执行："
    Write-Host "  python -m venv --system-site-packages .venv"
    Write-Host "  .venv\Scripts\python.exe -m pip install -U qwen-asr"
    exit 1
}
if (-not (Test-Path $modelConfig)) {
    Write-Host "[voice-studio] 缺少本地模型：$modelConfig"
    Write-Host "请先下载模型："
    Write-Host "  modelscope download --model Qwen/Qwen3-ASR-1.7B --local_dir models/Qwen3-ASR-1.7B"
    exit 1
}

$env:VOICE_STUDIO_ROOT = $root
$cargoArgs = @("run", "-q")
if ($Release) { $cargoArgs += "--release" }
$cargoArgs += "--"
if ($AppArgs) { $cargoArgs += $AppArgs }

Push-Location (Join-Path $root "app")
try {
    & cargo @cargoArgs
    exit $LASTEXITCODE
} finally {
    Pop-Location
}
