# Installs a self-contained portable Python runtime into <Root>\runtime\python
# and the packages needed by Voice Studio. Works on machines with no Python,
# no pip and no admin rights (PowerShell 5.1 + internet only).
#
#   .\scripts\bootstrap_env.ps1                      # downloader runtime (portable Python + modelscope/hf)
#   .\scripts\bootstrap_env.ps1 -Component asr       # + qwen-asr (and CUDA torch when NVIDIA GPU is present)
#   .\scripts\bootstrap_env.ps1 -Component tts       # + Kokoro read-aloud deps (kokoro/misaki/spacy; CUDA torch if available)
#   .\scripts\bootstrap_env.ps1 -Component all       # downloader + ASR + Kokoro read-aloud
#
# Output protocol: one JSON object per line on stdout
#   {"type":"status","message":"..."} / {"type":"done","python":"..."} / {"type":"error","error":"..."}
# Child-process output (pip etc.) is sent to stderr.
param(
    [string]$Root = (Split-Path -Parent $PSScriptRoot),
    [ValidateSet("download", "asr", "tts", "all")][string]$Component = "download",
    [string]$PythonVersion = "3.12.8",
    [switch]$Force
)
$ErrorActionPreference = "Stop"
$ProgressPreference = "SilentlyContinue"
try {
    [Console]::OutputEncoding = New-Object System.Text.UTF8Encoding($false)
    $OutputEncoding = New-Object System.Text.UTF8Encoding($false)
} catch { }
try { [Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12 } catch { }

if ([string]::IsNullOrWhiteSpace($Root)) {
    $Root = Split-Path -Parent $PSScriptRoot
}
$Root = [System.IO.Path]::GetFullPath($Root)
$runtime = Join-Path $Root "runtime\python"
$py = Join-Path $runtime "python.exe"
$logDir = Join-Path $Root "logs"
if (-not (Test-Path $logDir)) { New-Item -ItemType Directory -Force -Path $logDir | Out-Null }

function Emit([hashtable]$Obj) {
    [Console]::Out.WriteLine(($Obj | ConvertTo-Json -Compress))
    [Console]::Out.Flush()
}

function Invoke-Pip([string[]]$PipArgs) {
    $old = $ErrorActionPreference
    $ErrorActionPreference = "Continue"
    & $py -m pip @PipArgs *>&1 | ForEach-Object { [Console]::Error.WriteLine([string]$_) }
    $code = $LASTEXITCODE
    $ErrorActionPreference = $old
    return $code
}

function Test-PyModule([string]$Code) {
    $old = $ErrorActionPreference
    $ErrorActionPreference = "Continue"
    & $py -c $Code *> $null
    $code = $LASTEXITCODE
    $ErrorActionPreference = $old
    return ($code -eq 0)
}

function Download-File([string]$Url, [string]$OutFile) {
    $old = $ErrorActionPreference
    $ErrorActionPreference = "Continue"
    $ok = $false
    $wc = $null
    try {
        if (Test-Path $OutFile) { Remove-Item -Force $OutFile -ErrorAction SilentlyContinue }
        $wc = New-Object System.Net.WebClient
        $wc.Headers.Add("User-Agent", "VoiceStudio/1.0")
        $wc.DownloadFile($Url, $OutFile)
        if ((Test-Path $OutFile) -and ((Get-Item $OutFile).Length -ge 100000)) { $ok = $true }
    } catch {
        [Console]::Error.WriteLine("download failed: $Url : $($_.Exception.Message)")
    } finally {
        if ($wc) { $wc.Dispose() }
    }
    $ErrorActionPreference = $old
    if (-not $ok) {
        if (Test-Path $OutFile) { Remove-Item -Force $OutFile -ErrorAction SilentlyContinue }
        return $false
    }
    return $true
}

function Install-PortablePython {
    Emit @{ type = "status"; message = "下载便携 Python $PythonVersion …" }
    $tmp = Join-Path ([System.IO.Path]::GetTempPath()) ("voice-studio-py-" + [Guid]::NewGuid().ToString("N"))
    New-Item -ItemType Directory -Force -Path $tmp | Out-Null
    try {
        $nupkg = Join-Path $tmp "python.nupkg"
        $zip = Join-Path $tmp "python.zip"
        $custom = $env:VOICE_STUDIO_PYTHON_URL
        $urls = @()
        if ($custom) { $urls += $custom }
        $urls += @(
            "https://api.nuget.org/v3-flatcontainer/python/$PythonVersion/python.$PythonVersion.nupkg",
            "https://globalcdn.nuget.org/packages/python.$PythonVersion.nupkg",
            "https://nuget.cdn.azure.cn/v3-flatcontainer/python/$PythonVersion/python.$PythonVersion.nupkg"
        )
        $got = $false
        foreach ($u in $urls) {
            if (-not $u) { continue }
            if (Download-File $u $nupkg) { $got = $true; break }
            Emit @{ type = "status"; message = "Python 下载失败，尝试备用源…" }
        }
        if (-not $got) { throw "无法下载便携 Python（已尝试官方 NuGet 与备用源），请检查网络后重试" }
        Copy-Item -Force $nupkg $zip
        Emit @{ type = "status"; message = "解压便携 Python …" }
        $extract = Join-Path $tmp "extract"
        Expand-Archive -Path $zip -DestinationPath $extract -Force
        $tools = Join-Path $extract "tools"
        if (-not (Test-Path (Join-Path $tools "python.exe"))) {
            throw "便携 Python 压缩包结构异常（缺少 tools\\python.exe）"
        }
        if (Test-Path $runtime) { Remove-Item -Recurse -Force $runtime }
        $parent = Split-Path -Parent $runtime
        if (-not (Test-Path $parent)) { New-Item -ItemType Directory -Force -Path $parent | Out-Null }
        Move-Item -Path $tools -Destination $runtime
    } finally {
        if (Test-Path $tmp) { Remove-Item -Recurse -Force $tmp -ErrorAction SilentlyContinue }
    }
    if (-not (Test-Path $py)) { throw "便携 Python 安装失败：未找到 $py" }
    if (-not (Test-PyModule "import sys, pip")) {
        Emit @{ type = "status"; message = "初始化 pip …" }
        $old = $ErrorActionPreference
        $ErrorActionPreference = "Continue"
        & $py -m ensurepip --upgrade *>&1 | ForEach-Object { [Console]::Error.WriteLine([string]$_) }
        $ErrorActionPreference = $old
        if (-not (Test-PyModule "import sys, pip")) { throw "便携 Python 中 pip 初始化失败" }
    }
}

function Install-Packages([string[]]$Packages, [string]$Label, [switch]$NoDeps) {
    $indexes = @()
    if ($env:VOICE_STUDIO_PIP_INDEX_URL) { $indexes += $env:VOICE_STUDIO_PIP_INDEX_URL }
    elseif ($env:PIP_INDEX_URL) { $indexes += $env:PIP_INDEX_URL }
    $indexes += @("https://pypi.org/simple", "https://pypi.tuna.tsinghua.edu.cn/simple")
    $indexes = @($indexes | Where-Object { $_ } | Select-Object -Unique)
    $ok = $false
    foreach ($idx in $indexes) {
        Emit @{ type = "status"; message = "安装$Label（$($Packages -join ', ')）…" }
        $pipArgs = @("install", "--disable-pip-version-check", "--no-warn-script-location", "--retries", "2", "--timeout", "40", "-i", $idx)
        if ($NoDeps) { $pipArgs += "--no-deps" }
        $pipArgs += $Packages
        if ((Invoke-Pip $pipArgs) -eq 0) { $ok = $true; break }
        Emit @{ type = "status"; message = "源 $idx 安装失败，切换下一个源重试…" }
    }
    if (-not $ok) { throw "$Label 安装失败（pip 已尝试 $($indexes.Count) 个源）" }
}

function Ensure-Torch([bool]$HasNvidia) {
    if ($HasNvidia) {
        if ($Force -or -not (Test-PyModule "import torch, torchaudio; assert torch.cuda.is_available()")) {
            Emit @{ type = "status"; message = "安装 PyTorch CUDA 11.8（约 2–3 GB，请耐心等待）…" }
            $torchArgs = @("install", "--disable-pip-version-check", "--no-warn-script-location", "--retries", "2", "--timeout", "120",
                "torch==2.7.0", "torchaudio==2.7.0", "--index-url", "https://download.pytorch.org/whl/cu118")
            if ((Invoke-Pip $torchArgs) -ne 0) { throw "PyTorch CUDA 安装失败，请检查网络后重试" }
        }
    } else {
        if ($Force -or -not (Test-PyModule "import torch, torchaudio")) {
            Emit @{ type = "status"; message = "安装 PyTorch（CPU 版）…" }
            $torchArgs = @("install", "--disable-pip-version-check", "--no-warn-script-location", "--retries", "2", "--timeout", "120",
                "torch==2.7.0", "torchaudio==2.7.0", "--index-url", "https://download.pytorch.org/whl/cpu")
            if ((Invoke-Pip $torchArgs) -ne 0) { throw "PyTorch（CPU 版）安装失败，请检查网络后重试" }
        }
    }
}

try {
    Emit @{ type = "status"; message = "检测运行环境…" }
    $needPython = $Force -or -not (Test-Path $py) -or -not (Test-PyModule "import sys, pip")
    if ($needPython) {
        Install-PortablePython
    } else {
        Emit @{ type = "status"; message = "便携 Python 已存在" }
    }
    if (-not (Test-PyModule "import sys; print(sys.version)")) { throw "便携 Python 无法运行：$py" }

    $downloadMods = "import requests, huggingface_hub, modelscope"
    if ($Component -in @("download", "asr", "tts", "all")) {
        if ($Force -or -not (Test-PyModule $downloadMods)) {
            Install-Packages @("requests", "huggingface_hub", "modelscope") "下载依赖"
        } else {
            Emit @{ type = "status"; message = "下载依赖已就绪" }
        }
    }

    if ($Component -in @("asr", "tts", "all")) {
        $hasNvidia = $false
        try { if (Get-Command nvidia-smi -ErrorAction SilentlyContinue) { $hasNvidia = $true } } catch { }
        Ensure-Torch $hasNvidia
    }

    if ($Component -in @("asr", "all")) {
        if ($Force -or -not (Test-PyModule "import qwen_asr")) {
            Install-Packages @("qwen-asr") "听写依赖"
        } else {
            Emit @{ type = "status"; message = "听写依赖已就绪" }
        }
    }

    if ($Component -in @("tts", "all")) {
        if ($Force -or -not (Test-PyModule "import transformers")) {
            Install-Packages @("transformers==4.57.6") "Transformers 运行时"
        }
        if ($Force -or -not (Test-PyModule "import kokoro")) {
            Install-Packages @("kokoro==0.9.4") "Kokoro 核心包" -NoDeps
        }
        if ($Force -or -not (Test-PyModule "import misaki")) {
            Install-Packages @("misaki==0.9.4") "Misaki 文本前端" -NoDeps
        }
        $kokoroProbe = "import cn2an, jieba, pypinyin, num2words, loguru, addict, phonemizer, espeakng_loader, spacy; from misaki import espeak, zh"
        if ($Force -or -not (Test-PyModule $kokoroProbe)) {
            Install-Packages @("cn2an", "jieba", "ordered-set", "pypinyin", "pypinyin-dict", "loguru", "addict", "num2words", "espeakng-loader", "phonemizer-fork", "spacy", "regex") "Kokoro 朗读依赖"
        }
        if (-not (Test-PyModule "from kokoro import KModel, KPipeline; from misaki import espeak, zh; import torch, transformers, spacy")) {
            throw "Kokoro 朗读依赖校验失败"
        }
        Emit @{ type = "status"; message = "Kokoro 朗读依赖已就绪" }
    }

    if (-not (Test-PyModule "import sys, pip")) { throw "便携 Python 验证失败" }
    Emit @{ type = "done"; python = $py; component = $Component }
    exit 0
} catch {
    Emit @{ type = "error"; error = $_.Exception.Message }
    exit 1
}
