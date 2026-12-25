<#
.SYNOPSIS
    生成两个发布包：全新完整包 + 覆盖更新包（iced 原生宿主版）。

.DESCRIPTION
    iced 版产物结构（staging 目录）：

        JiaoLongControl.exe        主程序（Rust 原生 UI，无 WebView / 无前端资源）
        jlcctl.exe                 命令行工具（直接调用 jlc-hw 库）
        Drivers\Blding\*           EC 内核驱动（dll + sys）
        Drivers\PawnIO\*           PawnIO SMU 固件

    full   : 全新安装 / 换机 / 跨大版本升级
    update : 覆盖更新包。硬约定：**绝不含 config**，解压覆盖不会覆盖用户的
             config.yaml 与 adaptive-fan.json。

    另有 `JiaoLongControl-v{ver}_Setup.exe`（Inno Setup 安装包），由 installer.iss 编译。

.PARAMETER Build
    先执行 tools/build-ice.ps1 编译 Rust 宿主。

.PARAMETER Installer
    额外编译 Inno Setup 安装包。

.PARAMETER IsccPath
    指定 ISCC.exe 路径。

.EXAMPLE
    ./tools/pack-release.ps1 -Build -Installer
#>
param(
    [switch]$Build,
    [switch]$Installer,
    [string]$IsccPath = ""
)

$ErrorActionPreference = "Stop"
$ProgressPreference = "SilentlyContinue"

$repoRoot = Split-Path -Parent $PSScriptRoot
$workspace = Split-Path -Parent $repoRoot
$versionFile = Join-Path $repoRoot "JiaoLongControl/VERSION"
$rustRoot = Join-Path $repoRoot "JiaoLongControl/rust"
$releaseDir = Join-Path $rustRoot "target/release"
$distDir = Join-Path $workspace "dist"
$stageDir = Join-Path $distDir "stage-ice"

# ---------- 1. 可选：先编译 ----------
if ($Build) {
    Write-Host "[1/6] 编译 iced 宿主 ..." -ForegroundColor Cyan
    & (Join-Path $PSScriptRoot "build-ice.ps1")
    if ($LASTEXITCODE -ne 0) { throw "build-ice.ps1 失败 (exit $LASTEXITCODE)" }
}
else {
    Write-Host "[1/6] 跳过编译 (用现有 target/release)" -ForegroundColor DarkGray
}

$exePath = Join-Path $releaseDir "JiaoLongControl.exe"
if (-not (Test-Path $exePath)) { throw "找不到主程序: $exePath" }

# ---------- 2. 读版本号（唯一来源：JiaoLongControl/VERSION） ----------
$version = (Get-Content $versionFile -Raw).Trim().TrimStart('v', 'V')
if (-not $version) { throw "读不到版本号: $versionFile" }
Write-Host "[2/6] 版本 $version" -ForegroundColor Cyan

if (-not (Test-Path $distDir)) { New-Item -ItemType Directory -Path $distDir | Out-Null }
if (Test-Path $stageDir) { Remove-Item $stageDir -Recurse -Force }
New-Item -ItemType Directory -Path $stageDir | Out-Null

Add-Type -AssemblyName System.IO.Compression.FileSystem

function New-ZipFromFiles {
    param([string]$ZipPath, [System.IO.FileInfo[]]$Files, [string]$BaseDir)

    if (Test-Path $ZipPath) { Remove-Item $ZipPath -Force }
    $zip = [System.IO.Compression.ZipFile]::Open($ZipPath, 'Create')
    try {
        foreach ($f in $Files) {
            $rel = $f.FullName.Substring($BaseDir.Length).TrimStart('\', '/')
            [System.IO.Compression.ZipFileExtensions]::CreateEntryFromFile($zip, $f.FullName, $rel, 'Optimal') | Out-Null
        }
    }
    finally { $zip.Dispose() }
}

# ---------- 3. 组装 staging 目录 ----------
Write-Host "[3/6] 组装 staging 目录 ..." -ForegroundColor Cyan

Copy-Item $exePath (Join-Path $stageDir "JiaoLongControl.exe") -Force

# jlcctl：命令行工具，独立可用
$jlcctl = Join-Path $releaseDir "jlcctl.exe"
if (Test-Path $jlcctl) {
    Copy-Item $jlcctl (Join-Path $stageDir "jlcctl.exe") -Force
}

# 驱动资源：Rust 侧按 exe 同目录找 Drivers\Blding 与 Drivers\PawnIO
$driversSrc = Join-Path $repoRoot "JiaoLongControl/Drivers"
foreach ($sub in @("Blding", "PawnIO")) {
    $src = Join-Path $driversSrc $sub
    if (-not (Test-Path $src)) { throw "缺少驱动目录: $src" }
    $dst = Join-Path $stageDir "Drivers/$sub"
    New-Item -ItemType Directory -Path $dst -Force | Out-Null
    Copy-Item (Join-Path $src "*") $dst -Recurse -Force
}
Write-Host "      Drivers\Blding, Drivers\PawnIO 已复制" -ForegroundColor DarkGray

# ---------- 4. 全新完整包 ----------
Write-Host "[4/6] 打包 full ..." -ForegroundColor Cyan
$allFiles = Get-ChildItem -Path $stageDir -Recurse -File
$fullZip = Join-Path $distDir "JiaoLongControl-v$version-full.zip"
New-ZipFromFiles -ZipPath $fullZip -Files $allFiles -BaseDir $stageDir

# ---------- 5. 覆盖更新包 ----------
# 唯一硬约定: 排除 config（用户配置与学习数据）。
$excludePatterns = @(
    '\\config\\',
    '\.pdb$'
)
$updateFiles = $allFiles | Where-Object {
    $p = $_.FullName
    -not ($excludePatterns | Where-Object { $p -match $_ })
}
Write-Host "      共 $($allFiles.Count) 个文件，更新包保留 $($updateFiles.Count) 个" -ForegroundColor DarkGray

$updateZip = Join-Path $distDir "JiaoLongControl-v$version-update.zip"
New-ZipFromFiles -ZipPath $updateZip -Files $updateFiles -BaseDir $stageDir

# ---------- 6. 可选：编译 Inno Setup 安装包 ----------
$setupExe = $null
if ($Installer) {
    $iscc = $IsccPath
    if (-not $iscc) {
        $candidates = @(
            "$env:LOCALAPPDATA\Programs\Inno Setup 6\ISCC.exe",
            "$env:ProgramFiles\Inno Setup 6\ISCC.exe",
            "${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe",
            (Join-Path $workspace "tools/innosetup/ISCC.exe")
        )
        $iscc = $candidates | Where-Object { $_ -and (Test-Path $_) } | Select-Object -First 1
    }
    if (-not $iscc) {
        Write-Warning "未找到 ISCC.exe。装一次 Inno Setup 即可: winget install JRSoftware.InnoSetup --scope user"
        Write-Warning "本次跳过 Setup.exe, 只产出两个 zip。"
    }
    else {
        Write-Host "      编译安装包 ..." -ForegroundColor Cyan
        # ISCC 的 /D 传值在部分版本会被误判为第二个脚本, 这里改用环境变量, iss 内用 GetEnv 读取
        $env:JLC_VERSION = $version
        $env:JLC_PUBLISH = $stageDir
        & $iscc (Join-Path $PSScriptRoot "installer.iss") | Out-Null
        Remove-Item Env:\JLC_VERSION -ErrorAction SilentlyContinue
        Remove-Item Env:\JLC_PUBLISH -ErrorAction SilentlyContinue
        $setupExe = Join-Path $distDir ("JiaoLongControl-v" + $version + "_Setup.exe")
        if (Test-Path $setupExe) {
            Write-Host "      已生成 $(Split-Path $setupExe -Leaf)" -ForegroundColor DarkGray
        }
        else {
            Write-Warning "ISCC 执行完成但没找到输出文件: $setupExe"
            $setupExe = $null
        }
    }
}

# ---------- 校验清单 ----------
$targets = @($fullZip, $updateZip)
if ($setupExe) { $targets += $setupExe }

$lines = @()
foreach ($f in $targets) {
    $hash = (Get-FileHash $f -Algorithm SHA256).Hash
    $sizeMb = [math]::Round((Get-Item $f).Length / 1MB, 2)
    $lines += "$hash  $(Split-Path $f -Leaf)  ($sizeMb MB)"
}
$manifest = Join-Path $distDir "SHA256SUMS-v$version.txt"
$lines | Set-Content -Path $manifest -Encoding utf8

Write-Host "完成" -ForegroundColor Green
$lines | ForEach-Object { Write-Host "      $_" }
Write-Host "      清单: $manifest" -ForegroundColor DarkGray
