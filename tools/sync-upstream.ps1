#requires -Version 5.1
<#
.SYNOPSIS
  同步上游 (GaoXanSheng/JiaolongControl) 的更新到本 fork。

.DESCRIPTION
  1. 确保存在名为 upstream 的远端并拉取 windows/X86-64 分支
  2. 对比本分支与上游的提交差、打印上游 <AppVersion> 与本 fork 版本
  3. -Merge 时把 upstream/windows/X86-64 合并进当前分支；冲突时列出冲突文件并退出 2
  4. -AlignVersion 时（需配合 -Merge）按规则把 AppVersion 改成「上游前三段.1」

  fork 版本号规则: 前三段跟随上游最新版本, 第四段为 fork 修订号。
  上游发新版 -> 合并后前三段改成上游值、第四段回到 1。

.EXAMPLE
  powershell -ExecutionPolicy Bypass -File tools\sync-upstream.ps1          # 只检查
  powershell -ExecutionPolicy Bypass -File tools\sync-upstream.ps1 -Merge   # 拉取并合并
  powershell -ExecutionPolicy Bypass -File tools\sync-upstream.ps1 -Merge -AlignVersion
#>
param(
    [switch]$Merge,
    [switch]$AlignVersion
)

$ErrorActionPreference = 'Continue'

# 仓库根目录 = 本脚本所在 tools 的上一级
$repoRoot = Split-Path -Parent $PSScriptRoot
Set-Location $repoRoot

$upstreamUrl = 'https://ghfast.top/https://github.com/GaoXanSheng/JiaolongControl.git'
$upBranch = 'windows/X86-64'
$upRef = "upstream/$upBranch"
$csprojRel = 'JiaoLongControl/JiaoLongControl.csproj'

function Get-AppVersionFromText([string[]]$lines) {
    $text = ($lines -join "`n")
    $m = [regex]::Match($text, '<AppVersion>\s*([^<]+?)\s*</AppVersion>')
    if ($m.Success) { return $m.Groups[1].Value.Trim() }
    return ''
}

# 1. 远端 upstream
$remotes = @(& git remote)
if ($remotes -notcontains 'upstream') {
    & git remote add upstream $upstreamUrl | Out-Null
    Write-Host "[init] 已添加远端 upstream -> $upstreamUrl"
}

# 2. 拉取上游
Write-Host "[fetch] git fetch upstream $upBranch ..."
$fetchOut = & git fetch upstream $upBranch --prune 2>&1 | ForEach-Object { "$_" }
if ($LASTEXITCODE -ne 0) {
    Write-Host "[error] 拉取上游失败，请检查网络或代理 ($upstreamUrl)" -ForegroundColor Red
    exit 1
}

$curBranch = (& git branch --show-current).Trim()
$behind = [int](& git rev-list --count "HEAD..$upRef")
$ahead = [int](& git rev-list --count "$upRef..HEAD")

$upVer = ''
$upLines = & git show "${upRef}:$csprojRel" 2>$null
if ($LASTEXITCODE -eq 0 -and $upLines) { $upVer = Get-AppVersionFromText $upLines }
$curVer = ''
$curLines = Get-Content (Join-Path $repoRoot $csprojRel) -Encoding UTF8
$curVer = Get-AppVersionFromText $curLines

Write-Host ""
Write-Host "当前分支      : $curBranch"
Write-Host "上游最新提交  : $(& git log -1 --format='%h %ad %s' --date=short $upRef)"
Write-Host "上游 AppVersion : $upVer"
Write-Host "本 fork 版本   : $curVer"
Write-Host "待合并上游提交 : $behind 个 (本分支领先上游 $ahead 个)"
Write-Host ""

if ($behind -eq 0) {
    Write-Host "[ok] 已与上游同步，无需合并。"
    exit 0
}

if (-not $Merge) {
    Write-Host "[check] 上游有 $behind 个新提交。加 -Merge 合并到当前分支（可再加 -AlignVersion 对齐版本号）。"
    exit 0
}

# 3. 合并（要求工作区干净，避免把未提交改动卷进 merge）
$dirty = @(& git status --porcelain 2>$null)
if ($dirty.Count -gt 0) {
    Write-Host "[error] 工作区有未提交改动，请先 commit 或 stash 后再合并：" -ForegroundColor Red
    foreach ($d in $dirty) { Write-Host "  $d" }
    exit 2
}

Write-Host "[merge] git merge --no-edit $upRef"
& git merge --no-edit $upRef
if ($LASTEXITCODE -ne 0) {
    $conflicts = @(& git diff --name-only --diff-filter=U)
    Write-Host ""
    Write-Host "[conflict] 合并冲突，需要手工解决以下文件:" -ForegroundColor Yellow
    foreach ($f in $conflicts) { Write-Host "  - $f" }
    Write-Host ""
    Write-Host "冲突热点参考 FORK-NOTES.md 第七节: AutoFanControl.cs / JiaoLongConfig.cs / FanCurveEditor 相关。"
    Write-Host "解决后执行: git add -A; git commit; 再按上游版本对齐 AppVersion 前三段 + 第四段 .1"
    exit 2
}

Write-Host "[ok] 上游已合并。"

# 4. 版本号对齐（可选）
if ($AlignVersion) {
    if (-not $upVer) {
        Write-Warning "未能读取上游 AppVersion，跳过版本号对齐。"
        exit 0
    }
    $clean = $upVer.TrimStart('v', 'V')
    $parts = $clean.Split('.')
    if ($parts.Length -lt 3) {
        Write-Warning "上游版本号格式异常: $upVer，跳过对齐。"
        exit 0
    }
    $aligned = "$($parts[0]).$($parts[1]).$($parts[2]).1"
    $full = Join-Path $repoRoot $csprojRel
    $raw = Get-Content $full -Raw -Encoding UTF8
    $new = [regex]::Replace($raw, '<AppVersion>[^<]+</AppVersion>', "<AppVersion>$aligned</AppVersion>", 1)
    if ($new -eq $raw) {
        Write-Warning "未在 $csprojRel 中找到 AppVersion。"
    } else {
        $utf8NoBom = New-Object System.Text.UTF8Encoding($false)
        [System.IO.File]::WriteAllText($full, $new, $utf8NoBom)
        Write-Host "[version] AppVersion 已对齐为 $aligned (前三段=上游 $clean, 第四段回到 1)"
    }
}

Write-Host ""
Write-Host "后续步骤:"
Write-Host "  1. 核对冲突热点与 FORK-NOTES 改动是否保留完整"
Write-Host "  2. 更新 README/FORK-NOTES 版本号说明（如上游段位变化）"
Write-Host "  3. ./tools/pack-release.ps1 -Build -Installer -DotnetRoot tools\dotnet8"
Write-Host "  4. 提交并推送 fork: git push fork $upBranch"
exit 0
