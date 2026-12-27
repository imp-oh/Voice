# One-shot Windows setup for Voice Studio: Python sidecars + local models.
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

$venv = Join-Path $Root ".venv"
if (-not (Test-Path (Join-Path $venv "Scripts\python.exe"))) {
    python -m venv --system-site-packages $venv
}
$py = Join-Path $venv "Scripts\python.exe"
& $py -m pip install -q -U qwen-asr modelscope huggingface_hub
& $py -c "import torch; print('torch', torch.__version__, 'cuda', torch.cuda.is_available())"

$dl = Join-Path $Root "scripts\model_download.py"
$models = Join-Path $Root "models"
if (-not $SkipModels) {
    $preset = if ($AsrModel -eq "0.6B") { "qwen3-asr-0.6b" } else { "qwen3-asr-1.7b" }
    & $py $dl --models-dir $models --preset $preset --source modelscope | Out-Null
}

if ($WithReadAloud) {
    & (Join-Path $PSScriptRoot "setup-tts.ps1") -Root $Root -SkipModel:$SkipModels
    if (-not $SkipModels) {
        & $py $dl --models-dir $models --preset kokoro-82m-zh --source modelscope | Out-Null
    }
}
Write-Output "Voice Studio setup complete. Start with: .\scripts\start.ps1 -Release"
