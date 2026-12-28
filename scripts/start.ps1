param(
    [switch]$Release,
    [Parameter(ValueFromRemainingArguments = $true)]
    [string[]]$AppArgs
)
$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
$exe = Join-Path $root "Voice.exe"
$manifest = Join-Path $root "app\Cargo.toml"

if (Test-Path $exe) {
    $runArgs = @()
    if ($AppArgs) { $runArgs += $AppArgs }
    & $exe @runArgs
    exit $LASTEXITCODE
}
if (-not (Test-Path $manifest)) {
    Write-Host "[Voice] 找不到 Voice.exe 或 app\Cargo.toml：$root"
    exit 1
}

$env:VOICE_STUDIO_ROOT = $root
$cargoArgs = @("run", "-q", "--manifest-path", $manifest)
if ($Release) { $cargoArgs += "--release" }
$cargoArgs += "--"
if ($AppArgs) { $cargoArgs += $AppArgs }
& cargo @cargoArgs
exit $LASTEXITCODE
