<#
.SYNOPSIS
    生成两个发布包：全新完整包 + 覆盖更新包。

.DESCRIPTION
    full   : publish 目录全量打包，适合首次安装 / 换机 / 跨大版本升级
    update : 排除 config、runtimes、文档与调试文件，体积小，解压覆盖到旧版本目录即可
             约定：update 包绝不含 config，因此不会覆盖用户的 config.yaml 与 adaptive-fan.json

.PARAMETER Build
    先执行 dotnet publish 再打包（需要本地 SDK）。

.PARAMETER DotnetRoot
    指定 dotnet 根目录（本机没装 SDK 时指向工作区里那份）。

.EXAMPLE
    ./tools/pack-release.ps1 -Build -DotnetRoot ../tools/dotnet8
#>
param(
    [switch]$Build,
    [string]$DotnetRoot = "",
    [string]$Configuration = "Release",
    [string]$Platform = "x64"
)

$ErrorActionPreference = "Stop"
$ProgressPreference = "SilentlyContinue"

$repoRoot = Split-Path -Parent $PSScriptRoot
$project = Join-Path $repoRoot "JiaoLongControl/JiaoLongControl.csproj"
$publishDir = Join-Path $repoRoot "JiaoLongControl/bin/$Platform/$Configuration/net8.0-windows10.0.19041.0/publish"
$distDir = Join-Path $repoRoot "../dist"

# ---------- 1. 可选：先编译 ----------
if ($Build) {
    $dotnet = if ($DotnetRoot) { Join-Path $DotnetRoot "dotnet.exe" } else { "dotnet" }
    if ($DotnetRoot) { $env:DOTNET_ROOT = (Resolve-Path $DotnetRoot).Path }
    Write-Host "[1/4] 编译发布 ..." -ForegroundColor Cyan
    & $dotnet publish $project -c $Configuration -p:Platform=$Platform --nologo -v q
    if ($LASTEXITCODE -ne 0) { throw "dotnet publish 失败 (exit $LASTEXITCODE)" }
}

if (-not (Test-Path $publishDir)) { throw "找不到发布目录: $publishDir" }

# ---------- 2. 读版本号 ----------
$version = (Select-String -Path $project -Pattern '<AppVersion>([^<]+)</AppVersion>').Matches[0].Groups[1].Value
if (-not $version) { throw "读不到 AppVersion" }
Write-Host "[2/4] 版本 $version" -ForegroundColor Cyan

if (-not (Test-Path $distDir)) { New-Item -ItemType Directory -Path $distDir | Out-Null }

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

$allFiles = Get-ChildItem -Path $publishDir -Recurse -File

# ---------- 3. 全新完整包 ----------
Write-Host "[3/4] 打包 full ..." -ForegroundColor Cyan
$fullZip = Join-Path $distDir "JiaoLongControl-v$version-full.zip"
New-ZipFromFiles -ZipPath $fullZip -Files $allFiles -BaseDir $publishDir

# ---------- 4. 覆盖更新包 ----------
# 排除：config（用户数据）、runtimes（.NET 依赖，只有跨大版本才变）、调试符号、文档 xml、日志
$excludePatterns = @(
    '\\config\\',
    '\\runtimes\\',
    '\.pdb$',
    '\.xml$',
    '\.log$',
    '\\WebView2UserData\\'
)
$updateFiles = $allFiles | Where-Object {
    $p = $_.FullName
    -not ($excludePatterns | Where-Object { $p -match $_ })
}
Write-Host "      共 $($allFiles.Count) 个文件，更新包保留 $($updateFiles.Count) 个" -ForegroundColor DarkGray

$updateZip = Join-Path $distDir "JiaoLongControl-v$version-update.zip"
New-ZipFromFiles -ZipPath $updateZip -Files $updateFiles -BaseDir $publishDir

# ---------- 5. 校验清单 ----------
$lines = @()
foreach ($z in @($fullZip, $updateZip)) {
    $hash = (Get-FileHash $z -Algorithm SHA256).Hash
    $sizeMb = [math]::Round((Get-Item $z).Length / 1MB, 2)
    $lines += "$hash  $(Split-Path $z -Leaf)  ($sizeMb MB)"
}
$manifest = Join-Path $distDir "SHA256SUMS-v$version.txt"
$lines | Set-Content -Path $manifest -Encoding utf8

Write-Host "[4/4] 完成" -ForegroundColor Green
$lines | ForEach-Object { Write-Host "      $_" }
Write-Host "      清单: $manifest" -ForegroundColor DarkGray
