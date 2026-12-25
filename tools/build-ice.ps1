<#
.SYNOPSIS
    构建 iced 原生宿主 (JiaoLongControl.exe)。

.DESCRIPTION
    打包前的统一入口, 处理本机 Windows GNU 构建链路的几个坑:

      1. 链接器: MinGW 的 ld.exe 依赖外部 dlltool 生成 import lib, 且部分环境下
         产物在 pre-main 阶段崩溃 (0xC0000005)。改用 Rust 自带的 rust-lld
         (配置在 rust/.cargo/config.toml: linker + rustflags -C linker-flavor=ld.lld)。
      2. windres: embed-resource 需要 windres 编译 .rc (程序清单)。
         工作区 tools/llvm-dlltool 下是 NDK llvm-windres / llvm-dlltool 的 shim。
      3. windres 预处理: llvm-windres 需要 clang 做预处理器, 从 Android NDK 里找,
         探测顺序: ANDROID_NDK_HOME / ANDROID_NDK_ROOT / SDK 的 ndk 目录。
      4. cargo/rustup: 优先用工作区 tools/rust 那份 (便携, 不依赖系统安装),
         没有才用 PATH 上的 cargo。

.PARAMETER Profile
    release (默认) 或 debug。

.PARAMETER TestNoAdmin
    用 asInvoker 清单 (app-test.manifest) 而非 requireAdministrator, 仅供本地调试。

.PARAMETER Extra
    透传给 cargo build 的额外参数。

.EXAMPLE
    ./tools/build-ice.ps1
#>
param(
    [ValidateSet("release", "debug")]
    [string]$Profile = "release",
    [switch]$TestNoAdmin,
    [string[]]$Extra = @()
)

$ErrorActionPreference = "Stop"
$ProgressPreference = "SilentlyContinue"

$repoRoot = Split-Path -Parent $PSScriptRoot
$workspace = Split-Path -Parent $repoRoot
$rustDir = Join-Path $repoRoot "JiaoLongControl/rust"

# ---------- 1. 工具链环境 ----------
$envPaths = @()

# cargo: 工作区便携版优先
$portableCargo = Join-Path $workspace "tools/rust/cargo/bin"
if (Test-Path (Join-Path $portableCargo "cargo.exe")) {
    $envPaths += $portableCargo
    $env:CARGO_HOME = Join-Path $workspace "tools/rust/cargo"
    $env:RUSTUP_HOME = Join-Path $workspace "tools/rust/rustup"
}

# windres / dlltool shim
$shimDir = Join-Path $workspace "tools/llvm-dlltool"
if (Test-Path $shimDir) { $envPaths += $shimDir }

# clang: windres 预处理需要, 从 Android NDK 里找
function Find-NdkClangDir {
    $candidates = @()
    foreach ($v in @($env:ANDROID_NDK_HOME, $env:ANDROID_NDK_ROOT, $env:ANDROID_NDK)) {
        if ($v) { $candidates += $v }
    }
    $sdk = Join-Path $env:LOCALAPPDATA "Android/Sdk/ndk"
    if (Test-Path $sdk) {
        Get-ChildItem $sdk -Directory | Sort-Object Name -Descending | ForEach-Object {
            $candidates += $_.FullName
        }
    }
    foreach ($ndk in $candidates) {
        $bin = Join-Path $ndk "toolchains/llvm/prebuilt/windows-x86_64/bin"
        if (Test-Path (Join-Path $bin "clang.exe")) { return $bin }
    }
    return $null
}

$clangDir = Find-NdkClangDir
if ($clangDir) {
    $envPaths += $clangDir
}
else {
    Write-Warning "没找到 NDK clang, windres 预处理可能失败。装 Android NDK 或设 ANDROID_NDK_HOME。"
}

$env:PATH = ($envPaths -join ";") + ";" + $env:PATH

Write-Host "[1/2] 工具链:" -ForegroundColor Cyan
Write-Host "      cargo    : $(& cargo --version)" -ForegroundColor DarkGray
Write-Host "      windres  : $(if (Test-Path (Join-Path $shimDir 'windres.exe')) { 'shim ok' } else { '缺失' })" -ForegroundColor DarkGray
Write-Host "      clang    : $(if ($clangDir) { Split-Path $clangDir -Parent | Split-Path -Leaf } else { '缺失' })" -ForegroundColor DarkGray

# ---------- 2. cargo build ----------
$profileArgs = @("--profile", $Profile)
$cmdArgs = @("build") + $profileArgs + @("-p", "jiaolong-ice")
if ($TestNoAdmin) {
    $env:JLC_TEST_NOADMIN = "1"
    Write-Host "      清单: asInvoker (测试版)" -ForegroundColor Yellow
}
else {
    Remove-Item Env:\JLC_TEST_NOADMIN -ErrorAction SilentlyContinue
    Write-Host "      清单: requireAdministrator (正式版)" -ForegroundColor DarkGray
}
if ($Extra.Count -gt 0) { $cmdArgs += $Extra }

Push-Location $rustDir
try {
    Write-Host "[2/2] cargo $($cmdArgs -join ' ') ..." -ForegroundColor Cyan
    & cargo @cmdArgs
    if ($LASTEXITCODE -ne 0) { throw "cargo build 失败 (exit $LASTEXITCODE)" }
}
finally { Pop-Location }

$exe = Join-Path $rustDir "target/$Profile/JiaoLongControl.exe"
if (-not (Test-Path $exe)) { throw "没找到产物: $exe" }
$size = [math]::Round((Get-Item $exe).Length / 1MB, 2)
Write-Host "完成: $exe ($size MB)" -ForegroundColor Green
