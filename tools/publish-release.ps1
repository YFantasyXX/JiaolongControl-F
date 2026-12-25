<#
.SYNOPSIS
    发布 GitHub Release: 建 tag/Release 并上传 dist 下全部产物（full/update zip、Setup.exe、SHA256SUMS 清单）。

.DESCRIPTION
    凭据来源 (按顺序):
      1. 参数 -Token 显式传入
      2. 工作区根目录 .gh-token.txt (只放一行 token)
      3. 环境变量 GH_TOKEN / GITHUB_TOKEN

    因为 github.com 主站可能连不通 (代理 502), 这里只走 api.github.com 与
    uploads.github.com, 不用 gh CLI 的 device flow。

.PARAMETER Version
    版本号, 默认读 JiaoLongControl/VERSION。

.PARAMETER NotesFile
    Release 说明文件, 默认 dist/RELEASE-NOTES-v{版本}.md, 不存在时用占位文本。

.EXAMPLE
    ./tools/publish-release.ps1
#>
param(
    [string]$Version = "",
    [string]$Token = "",
    [string]$TokenFile = "",
    [string]$NotesFile = "",
    [switch]$Draft,
    # 不加此开关只做预演, 不会真的创建 Release —— 默认构建是 BETA, 发布由用户显式决定
    [switch]$Publish
)

$ErrorActionPreference = "Stop"
$ProgressPreference = "SilentlyContinue"

$repoRoot = Split-Path -Parent $PSScriptRoot
$workspace = Split-Path -Parent $repoRoot
$versionFile = Join-Path $repoRoot "JiaoLongControl/VERSION"
$distDir = Join-Path $workspace "dist"

$owner = "YFantasyXX"
$repo = "JiaolongControl-F"
$target = "windows/X86-64"

if (-not $Version) {
    $Version = (Get-Content $versionFile -Raw).Trim().TrimStart('v', 'V')
}
if (-not $Version) { throw "读不到版本号" }
$tag = "v$Version"

# ---------- 凭据 ----------
if (-not $Token) {
    if (-not $TokenFile) { $TokenFile = Join-Path $workspace ".gh-token.txt" }
    if (Test-Path $TokenFile) { $Token = (Get-Content $TokenFile -Raw).Trim() }
}
if (-not $Token) { $Token = $env:GH_TOKEN }
if (-not $Token) { $Token = $env:GITHUB_TOKEN }
if (-not $Token -or $Token.Length -lt 20) {
    throw "没有可用 token。把 token 写到 $TokenFile (只放一行), 或用 -Token 传入。"
}

$headers = @{
    "Authorization"        = "Bearer $Token"
    "Accept"               = "application/vnd.github+json"
    "X-GitHub-Api-Version" = "2022-11-28"
    "User-Agent"           = "jiaolong-publish"
}
$apiBase = "https://api.github.com/repos/$owner/$repo"

# PowerShell 5.1 的 -Body 字符串按 ISO-8859-1 发送 (中文被毁, 触发 422),
# 且 -InFile 在 PATCH 上不可靠。统一转成 UTF-8 字节数组再发。
function Invoke-GitHubJson {
    param(
        [Parameter(Mandatory)][string]$Uri,
        [Parameter(Mandatory)][string]$Method,
        $Payload = $null
    )
    if ($null -eq $Payload) {
        return Invoke-RestMethod -Uri $Uri -Headers $headers -Method $Method
    }
    # 用 ConvertTo-Json -InputObject (不用管道):
    # 管道会把 hashtable 里的 string 值包成 PSObject, 序列化成 {"value":...} 结构。
    $json = ConvertTo-Json -InputObject $Payload -Depth 8
    $bytes = [Text.Encoding]::UTF8.GetBytes($json)
    return Invoke-RestMethod -Uri $Uri -Headers $headers -Method $Method `
        -Body $bytes -ContentType "application/json; charset=utf-8"
}

# ---------- 校验产物 ----------
# SHA256SUMS 清单必须随 Release 上传：Atom 回退路径（API 无 digest 时）与客户端更新校验都靠它解析校验值
$assets = @(
    "JiaoLongControl-v$Version-full.zip",
    "JiaoLongControl-v$Version-update.zip",
    "JiaoLongControl-v${Version}_Setup.exe",
    "SHA256SUMS-v$Version.txt"
) | ForEach-Object { Join-Path $distDir $_ }

$missing = $assets | Where-Object { -not (Test-Path $_) }
if ($missing) {
    throw "缺少产物, 先跑 tools/pack-release.ps1 -Installer :`n  " + ($missing -join "`n  ")
}

if (-not $NotesFile) { $NotesFile = Join-Path $distDir "RELEASE-NOTES-$tag.md" }
# 用 [IO.File]::ReadAllText + UTF8:
#   1) Get-Content -Raw 在 PS 5.1 里不带 -Encoding 时按 ANSI 解码, 中文会变乱码
#   2) 返回的 string 带 PSObject 包装, 直接进 ConvertTo-Json 会变成 {"value":...}
$notes = if (Test-Path $NotesFile) {
    [IO.File]::ReadAllText($NotesFile, [Text.Encoding]::UTF8)
}
else {
    "## $Version`n`n详见仓库 FORK-NOTES.md。"
}
Write-Host "[1/3] 版本 $Version, 说明 $([IO.Path]::GetFileName($NotesFile))" -ForegroundColor Cyan

if (-not $Publish) {
    Write-Host "[预演] 版本 $Version, 目标 $tag" -ForegroundColor Yellow
    Write-Host "       将上传:" -ForegroundColor Yellow
    foreach ($p in $assets) {
        $mark = if (Test-Path $p) { "OK" } else { "缺失" }
        Write-Host ("         [{0}] {1}" -f $mark, (Split-Path $p -Leaf)) -ForegroundColor DarkGray
    }
    Write-Host "       未加 -Publish, 什么都没做。要真发 Release 请加 -Publish。" -ForegroundColor Yellow
    return
}


# ---------- 建/取 Release ----------
$existing = $null
try {
    $existing = Invoke-RestMethod -Uri "$apiBase/releases/tags/$tag" -Headers $headers -Method Get
}
catch {
    $existing = $null
}

if ($existing) {
    Write-Host "[2/3] Release $tag 已存在 (id $($existing.id)), 复用并更新说明" -ForegroundColor Cyan
    # 已存在的 Release 也要更新说明, 否则上一版说明会留在页面上
    $release = Invoke-GitHubJson -Uri "$apiBase/releases/$($existing.id)" -Method Patch -Payload @{
        tag_name         = $tag
        target_commitish = $target
        name             = "JiaoLongControl $Version"
        body             = $notes
        draft            = [bool]$Draft
        prerelease       = $false
    }
}
else {
    $release = Invoke-GitHubJson -Uri "$apiBase/releases" -Method Post -Payload @{
        tag_name         = $tag
        target_commitish = $target
        name             = "JiaoLongControl $Version"
        body             = $notes
        draft            = [bool]$Draft
        prerelease       = $false
    }
    Write-Host "[2/3] 已创建 Release $tag (id $($release.id))" -ForegroundColor Cyan
}

$uploadUrl = ($release.upload_url -split "\{")[0]

# ---------- 上传附件 ----------
Write-Host "[3/3] 上传附件 ..." -ForegroundColor Cyan
$current = @{}
foreach ($a in $release.assets) { $current[$a.name] = $a }

foreach ($path in $assets) {
    $name = Split-Path $path -Leaf
    $size = (Get-Item $path).Length

    if ($current.ContainsKey($name)) {
        $same = ($current[$name].size -eq $size)
        # 体积相同也可能是不同内容（如 SHA256SUMS 清单长度恰好一致），有 digest 时按 SHA256 复核
        if ($same -and $current[$name].digest) {
            $localDigest = "sha256:" + (Get-FileHash $path -Algorithm SHA256).Hash.ToLowerInvariant()
            $same = ($current[$name].digest.ToString().ToLowerInvariant() -eq $localDigest)
        }
        if ($same) {
            Write-Host "      $name 已是最新 ($([math]::Round($size/1MB,2)) MB)" -ForegroundColor DarkGray
            continue
        }
        Invoke-RestMethod -Uri "$apiBase/releases/assets/$($current[$name].id)" -Headers $headers -Method Delete
        Write-Host "      $name 旧版本内容已变化或已删除, 重新上传" -ForegroundColor DarkGray
    }

    $ctype = if ($name -like "*_Setup.exe") {
        "application/vnd.microsoft.portable-executable"
    }
    elseif ($name -like "SHA256SUMS-*.txt") {
        "text/plain; charset=utf-8"
    }
    else { "application/zip" }
    # 附件几十 MB, 网络抖动会偶发失败; 重试两次并对比 digest
    $uploaded = $null
    for ($try = 1; $try -le 3; $try++) {
        try {
            $uploaded = Invoke-RestMethod -Uri "$uploadUrl`?name=$name" -Headers $headers -Method Post `
                -ContentType $ctype -InFile $path -TimeoutSec 1800
            break
        }
        catch {
            Write-Host "      $name 上传失败 (第 $try 次): $($_.Exception.Message)" -ForegroundColor Yellow
            if ($try -lt 3) { Start-Sleep -Seconds (5 * $try) }
        }
    }
    if ($null -eq $uploaded) {
        throw "上传附件失败: $name"
    }
    Write-Host ("      {0}  {1} MB  {2}" -f $name, [math]::Round($uploaded.size/1MB, 2), $uploaded.digest) -ForegroundColor Green
}

$final = Invoke-RestMethod -Uri "$apiBase/releases/$($release.id)" -Headers $headers -Method Get
Write-Host ""
Write-Host "发布完成: $($final.html_url)" -ForegroundColor Green
Write-Host "draft=$($final.draft) prerelease=$($final.prerelease) tag=$($final.tag_name)" -ForegroundColor DarkGray
