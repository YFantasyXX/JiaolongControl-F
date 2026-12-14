<#
.SYNOPSIS
    生成两个发布包：全新完整包 + 覆盖更新包。

.DESCRIPTION
    full   : publish 目录全量打包，适合首次安装 / 换机 / 跨大版本升级
    update : 排除 config、文档与调试文件，解压覆盖到旧版本目录即可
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
    [switch]$Installer,
    [string]$DotnetRoot = "",
    [string]$Configuration = "Release",
    [string]$Platform = "x64",
    [string]$IsccPath = ""
)

$ErrorActionPreference = "Stop"
$ProgressPreference = "SilentlyContinue"

$repoRoot = Split-Path -Parent $PSScriptRoot
$project = Join-Path $repoRoot "JiaoLongControl/JiaoLongControl.csproj"
$tfmDir = Join-Path $repoRoot "JiaoLongControl/bin/$Platform/$Configuration/net8.0-windows10.0.19041.0"
# 自包含发布在 win-x64 子目录, 框架依赖型直接在 publish; 优先前者
$publishDir = Join-Path $tfmDir "win-x64/publish"
if (-not (Test-Path $publishDir)) { $publishDir = Join-Path $tfmDir "publish" }
$distDir = Join-Path $repoRoot "../dist"

# ---------- 1. 可选：先编译 ----------
if ($Build) {
    $dotnet = if ($DotnetRoot) { Join-Path $DotnetRoot "dotnet.exe" } else { "dotnet" }
    if ($DotnetRoot) { $env:DOTNET_ROOT = (Resolve-Path $DotnetRoot).Path }
    Write-Host "[1/6] 编译发布 ..." -ForegroundColor Cyan
    & $dotnet publish $project -c $Configuration -p:Platform=$Platform --nologo -v q
    if ($LASTEXITCODE -ne 0) { throw "dotnet publish 失败 (exit $LASTEXITCODE)" }
}

if (-not (Test-Path $publishDir)) { throw "找不到发布目录: $publishDir" }

# ---------- 2. 读版本号 ----------
$version = (Select-String -Path $project -Pattern '<AppVersion>([^<]+)</AppVersion>').Matches[0].Groups[1].Value
if (-not $version) { throw "读不到 AppVersion" }
Write-Host "[2/6] 版本 $version" -ForegroundColor Cyan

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
Write-Host "[3/6] 打包 full ..." -ForegroundColor Cyan
$fullZip = Join-Path $distDir "JiaoLongControl-v$version-full.zip"
New-ZipFromFiles -ZipPath $fullZip -Files $allFiles -BaseDir $publishDir

# ---------- 4. 覆盖更新包 ----------
# 唯一硬约定: 排除 config（用户配置与学习数据）, 解压覆盖不会覆盖 config.yaml / adaptive-fan.json。
# 自包含发布后运行时 DLL 占据主要体积且随 SDK 补丁变化, 不再排除, 以免新旧运行时混装。
$excludePatterns = @(
    '\\config\\',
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

# ---------- 5. 可选：编译 Inno Setup 安装包 ----------
$setupExe = $null
if ($Installer) {
    $iscc = $IsccPath
    if (-not $iscc) {
        $candidates = @(
            "$env:LOCALAPPDATA\Programs\Inno Setup 6\ISCC.exe",
            "$env:ProgramFiles\Inno Setup 6\ISCC.exe",
            "${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe",
            (Join-Path $repoRoot "../tools/innosetup/ISCC.exe")
        )
        $iscc = $candidates | Where-Object { $_ -and (Test-Path $_) } | Select-Object -First 1
    }
    if (-not $iscc) {
        Write-Warning "未找到 ISCC.exe。装一次 Inno Setup 即可: winget install JRSoftware.InnoSetup --scope user"
        Write-Warning "本次跳过 Setup.exe, 只产出两个 zip。"
    }
    else {
        Write-Host "[4/6] 编译安装包 ..." -ForegroundColor Cyan
        # ISCC 的 /D 传值在部分版本会被误判为第二个脚本, 这里改用环境变量, iss 内用 GetEnv 读取
        $env:JLC_VERSION = $version
        $env:JLC_PUBLISH = $publishDir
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

# ---------- 6. 校验清单 ----------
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
