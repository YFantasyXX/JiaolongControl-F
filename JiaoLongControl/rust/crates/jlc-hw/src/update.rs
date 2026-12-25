//! 界面内检查 / 下载 / 启动更新（Rust 移植自 Server/Core/Controllers/UpdateController.cs +
//! Utils/InnoUpdater.cs 的 Release 解析与版本比较）。
//!
//! 网络走 WinHTTP（系统 schannel，无第三方 TLS 依赖）：REST API + Atom feed 各带国内镜像
//! 并行探测；下载分块汇报进度，边下载边算 SHA256（纯 Rust FIPS 180-4 实现），
//! 校验值优先取 API asset 的 `digest`，否则下载 Release 附带的 `SHA256SUMS-v{ver}.txt` 解析；
//! 拿不到校验值或校验不通过一律失败关闭（删除文件、不执行）；通过后经 cmd 延迟启动安装包并写
//! `update-pending` 让宿主退出。

use serde_json::{json, Value};
use std::ffi::c_void;
use std::os::windows::process::CommandExt;
use std::process::Command;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

const REPO_API_URL: &str = "https://api.github.com/repos/YFantasyXX/JiaolongControl-F/releases/latest";
const ATOM_URL: &str = "https://github.com/YFantasyXX/JiaolongControl-F/releases.atom";
const MIRROR_PREFIX: &str = "https://gh-proxy.org/";
const SETUP_DOWNLOAD_BASE: &str = "https://github.com/YFantasyXX/JiaolongControl-F/releases/download/";
/// 安装包下载体积上限（防御异常大流/磁盘耗尽）
const MAX_SETUP_BYTES: u64 = 256 * 1024 * 1024;
/// SHA256SUMS 清单文本大小上限
const MAX_CHECKSUM_BYTES: usize = 64 * 1024;

const WINHTTP_ACCESS_TYPE_DEFAULT_PROXY: u32 = 0;
const WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY: u32 = 4;
const WINHTTP_FLAG_SECURE: u32 = 0x0080_0000;
const WINHTTP_QUERY_CONTENT_LENGTH: u32 = 5;
const WINHTTP_QUERY_STATUS_CODE: u32 = 19;
const WINHTTP_QUERY_FLAG_NUMBER: u32 = 0x2000_0000;
const ERROR_INSUFFICIENT_BUFFER: u32 = 122;
const INTERNET_DEFAULT_HTTPS_PORT: u16 = 443;
const INTERNET_DEFAULT_HTTP_PORT: u16 = 80;
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const CREATE_BREAKAWAY_FROM_JOB: u32 = 0x0100_0000;

type HInternet = *mut c_void;

#[link(name = "winhttp")]
extern "system" {
    fn WinHttpOpen(
        agent: *const u16,
        access_type: u32,
        proxy: *const u16,
        bypass: *const u16,
        flags: u32,
    ) -> HInternet;
    fn WinHttpConnect(
        session: HInternet,
        host: *const u16,
        port: u16,
        reserved: u32,
    ) -> HInternet;
    fn WinHttpOpenRequest(
        connect: HInternet,
        verb: *const u16,
        object: *const u16,
        version: *const u16,
        referrer: *const u16,
        accept_types: *const *const u16,
        flags: u32,
    ) -> HInternet;
    fn WinHttpSendRequest(
        request: HInternet,
        headers: *const u16,
        headers_len: u32,
        optional: *mut c_void,
        optional_len: u32,
        total_len: u32,
        context: usize,
    ) -> i32;
    fn WinHttpReceiveResponse(request: HInternet, reserved: *mut c_void) -> i32;
    fn WinHttpReadData(request: HInternet, buffer: *mut c_void, to_read: u32, read: *mut u32) -> i32;
    fn WinHttpQueryHeaders(
        request: HInternet,
        info_level: u32,
        name: *const u16,
        buffer: *mut c_void,
        buffer_len: *mut u32,
        index: *mut u32,
    ) -> i32;
    fn WinHttpSetTimeouts(
        handle: HInternet,
        resolve_ms: i32,
        connect_ms: i32,
        send_ms: i32,
        receive_ms: i32,
    ) -> i32;
    fn WinHttpCloseHandle(handle: HInternet) -> i32;
    fn GetLastError() -> u32;
}

struct WinHttpHandle(HInternet);
impl Drop for WinHttpHandle {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { WinHttpCloseHandle(self.0) };
        }
    }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

struct UrlParts {
    host: String,
    port: u16,
    path: String,
    secure: bool,
}

fn parse_url(url: &str) -> Result<UrlParts, String> {
    let (scheme, rest) = url
        .split_once("://")
        .ok_or_else(|| format!("无效 URL: {url}"))?;
    let secure = scheme.eq_ignore_ascii_case("https");
    let (hostport, path) = match rest.find('/') {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, "/"),
    };
    let (host, port) = match hostport.rsplit_once(':') {
        Some((h, p)) => (
            h.to_string(),
            p.parse::<u16>().map_err(|_| format!("无效端口: {p}"))?,
        ),
        None => (
            hostport.to_string(),
            if secure {
                INTERNET_DEFAULT_HTTPS_PORT
            } else {
                INTERNET_DEFAULT_HTTP_PORT
            },
        ),
    };
    if host.is_empty() {
        return Err(format!("无效主机: {url}"));
    }
    Ok(UrlParts {
        host,
        port,
        path: path.to_string(),
        secure,
    })
}

fn open_request(url: &str, timeout_ms: i32) -> Result<HInternet, String> {
    let parts = parse_url(url)?;
    let agent = wide("Mozilla/5.0 (Windows NT 10.0; Win64; x64)");
    let session = unsafe {
        let s = WinHttpOpen(
            agent.as_ptr(),
            WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
            std::ptr::null(),
            std::ptr::null(),
            0,
        );
        if s.is_null() {
            WinHttpOpen(
                agent.as_ptr(),
                WINHTTP_ACCESS_TYPE_DEFAULT_PROXY,
                std::ptr::null(),
                std::ptr::null(),
                0,
            )
        } else {
            s
        }
    };
    if session.is_null() {
        return Err(format!("WinHttpOpen 失败 ({})", unsafe { GetLastError() }));
    }
    let session = WinHttpHandle(session);
    unsafe {
        WinHttpSetTimeouts(session.0, timeout_ms.min(4000), timeout_ms, timeout_ms, timeout_ms);
    }
    let host = wide(&parts.host);
    let connect = unsafe { WinHttpConnect(session.0, host.as_ptr(), parts.port, 0) };
    if connect.is_null() {
        return Err(format!("WinHttpConnect 失败 ({})", unsafe { GetLastError() }));
    }
    // 保持 session 存活直到请求结束：把 session 句柄附着到返回结构
    let connect = WinHttpHandle(connect);
    let path = wide(&parts.path);
    let verb = wide("GET");
    let flags = if parts.secure { WINHTTP_FLAG_SECURE } else { 0 };
    let request = unsafe {
        WinHttpOpenRequest(
            connect.0,
            verb.as_ptr(),
            path.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            std::ptr::null(),
            flags,
        )
    };
    if request.is_null() {
        return Err(format!("WinHttpOpenRequest 失败 ({})", unsafe { GetLastError() }));
    }
    let req_handle = WinHttpHandle(request);
    // 将 connect/session 的生命周期挂在 request 之后释放（存进自定义包装）
    let wrapped = Box::new(OwningRequest {
        request: req_handle,
        _connect: connect,
        _session: session,
    });
    Ok(Box::leak(wrapped) as *mut OwningRequest as HInternet)
}

struct OwningRequest {
    request: WinHttpHandle,
    _connect: WinHttpHandle,
    _session: WinHttpHandle,
}

fn close_request(h: HInternet) {
    unsafe {
        drop(Box::from_raw(h as *mut OwningRequest));
    }
}

fn send_and_receive(h: HInternet) -> Result<(), String> {
    let req = unsafe { &*(h as *const OwningRequest) };
    let ok = unsafe {
        WinHttpSendRequest(
            req.request.0,
            std::ptr::null(),
            0,
            std::ptr::null_mut(),
            0,
            0,
            0,
        )
    };
    if ok == 0 {
        return Err(format!("WinHttpSendRequest 失败 ({})", unsafe { GetLastError() }));
    }
    let ok = unsafe { WinHttpReceiveResponse(req.request.0, std::ptr::null_mut()) };
    if ok == 0 {
        return Err(format!("WinHttpReceiveResponse 失败 ({})", unsafe { GetLastError() }));
    }
    let mut status = 0u32;
    let mut len = std::mem::size_of::<u32>() as u32;
    let q = unsafe {
        WinHttpQueryHeaders(
            req.request.0,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            std::ptr::null(),
            &mut status as *mut u32 as *mut c_void,
            &mut len,
            std::ptr::null_mut(),
        )
    };
    if q != 0 && status != 0 && !(200..300).contains(&status) {
        return Err(format!("HTTP {status}"));
    }
    Ok(())
}

fn content_length(h: HInternet) -> u64 {
    let req = unsafe { &*(h as *const OwningRequest) };
    let mut len = 0u32;
    let mut size = std::mem::size_of::<u32>() as u32;
    let ok = unsafe {
        WinHttpQueryHeaders(
            req.request.0,
            WINHTTP_QUERY_CONTENT_LENGTH | WINHTTP_QUERY_FLAG_NUMBER,
            std::ptr::null(),
            &mut len as *mut u32 as *mut c_void,
            &mut size,
            std::ptr::null_mut(),
        )
    };
    if ok != 0 {
        len as u64
    } else {
        0
    }
}

fn read_chunk(h: HInternet, buf: &mut [u8]) -> Result<usize, String> {
    let req = unsafe { &*(h as *const OwningRequest) };
    let mut n = 0u32;
    let ok = unsafe {
        WinHttpReadData(
            req.request.0,
            buf.as_mut_ptr() as *mut c_void,
            buf.len() as u32,
            &mut n,
        )
    };
    if ok == 0 {
        return Err(format!("WinHttpReadData 失败 ({})", unsafe { GetLastError() }));
    }
    Ok(n as usize)
}

fn http_get_text_limited(url: &str, timeout_ms: i32, max_bytes: usize) -> Result<String, String> {
    let h = open_request(url, timeout_ms)?;
    let result = (|| -> Result<String, String> {
        send_and_receive(h)?;
        let mut out: Vec<u8> = Vec::new();
        let mut buf = [0u8; 16384];
        loop {
            let n = read_chunk(h, &mut buf)?;
            if n == 0 {
                break;
            }
            if out.len() + n > max_bytes {
                return Err("响应过大".to_string());
            }
            out.extend_from_slice(&buf[..n]);
        }
        Ok(String::from_utf8_lossy(&out).to_string())
    })();
    close_request(h);
    result
}

/// 同步 GET 文本（探测上限 8MB）。
pub fn http_get_text(url: &str, timeout_ms: i32) -> Result<String, String> {
    http_get_text_limited(url, timeout_ms, 8 * 1024 * 1024)
}

#[derive(Debug, Clone, Default)]
pub struct ReleaseInfo {
    pub tag: String,
    pub name: String,
    pub notes: String,
    pub setup_url: String,
    pub setup_size: i64,
    pub published_at: String,
    /// 安装包 SHA256（64 位小写 hex）：取自 API asset 的 `digest`（`sha256:...`），可能为空
    pub setup_sha256: String,
    /// SHA256SUMS 清单 URL（`{BASE}{tag}/SHA256SUMS-v{ver}.txt`）：API digest 不可得时下载解析
    pub checksum_url: String,
}

fn json_str(root: &Value, key: &str) -> String {
    root.get(key).and_then(|v| v.as_str()).unwrap_or("").to_string()
}

/// 规范化 SHA256 文本（可带 `sha256:` 前缀 / BOM / 大小写），仅接受 64 位 hex。
fn normalize_sha256(raw: &str) -> Option<String> {
    let s = raw.trim().trim_start_matches('\u{feff}').trim();
    let hex = match s
        .strip_prefix("sha256:")
        .or_else(|| s.strip_prefix("SHA256:"))
        .or_else(|| s.strip_prefix("Sha256:"))
    {
        Some(rest) => rest.trim(),
        None => s,
    };
    if hex.len() == 64 && hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        Some(hex.to_ascii_lowercase())
    } else {
        None
    }
}

/// 更新包/清单 URL 必须落在本仓库 GitHub Releases 下载路径内（可带国内镜像前缀），
/// 防止 API/Atom 被篡改后诱导 daemon 去任意主机下载或执行。
fn is_allowed_release_url(url: &str) -> bool {
    if url.is_empty() || url.len() > 2048 || url.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return false;
    }
    let bare = url.strip_prefix(MIRROR_PREFIX).unwrap_or(url);
    let Some(rest) = bare.strip_prefix(SETUP_DOWNLOAD_BASE) else {
        return false;
    };
    if rest.is_empty() || rest.starts_with('/') || rest.contains('\\') || rest.contains("..") {
        return false;
    }
    true
}

/// 由 tag 构造校验清单 URL：`{BASE}{tag}/SHA256SUMS-v{ver}.txt`（ver 去掉前导 v）。
fn checksum_url_for_tag(tag: &str) -> Option<String> {
    if tag.is_empty()
        || tag.len() > 64
        || !tag
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
    {
        return None;
    }
    let ver = tag
        .strip_prefix('v')
        .or_else(|| tag.strip_prefix('V'))
        .unwrap_or(tag);
    if ver.is_empty() {
        return None;
    }
    let url = format!(
        "{SETUP_DOWNLOAD_BASE}{}/SHA256SUMS-v{}.txt",
        percent_encode(tag),
        percent_encode(ver)
    );
    if is_allowed_release_url(&url) {
        Some(url)
    } else {
        None
    }
}

/// 解析 pack-release.ps1 生成的 SHA256SUMS 清单：`<hash>  <文件名>  (<n> MB)`，
/// 返回文件名包含 `file_suffix` 的那一行的 64 位 hex hash。
fn parse_sha256_manifest(text: &str, file_suffix: &str) -> Option<String> {
    let suffix = file_suffix.to_ascii_lowercase();
    for line in text.lines() {
        let line = line.trim().trim_start_matches('\u{feff}').trim();
        if line.is_empty() || !line.to_ascii_lowercase().contains(&suffix) {
            continue;
        }
        if let Some(first) = line.split_whitespace().next() {
            if let Some(h) = normalize_sha256(first) {
                return Some(h);
            }
        }
    }
    None
}

fn parse_api_release(json_text: &str) -> Option<ReleaseInfo> {
    let root: Value = serde_json::from_str(json_text).ok()?;
    let mut info = ReleaseInfo {
        tag: json_str(&root, "tag_name"),
        name: json_str(&root, "name"),
        notes: json_str(&root, "body"),
        published_at: json_str(&root, "published_at"),
        ..Default::default()
    };
    if info.tag.is_empty() {
        return None;
    }
    if let Some(assets) = root.get("assets").and_then(|v| v.as_array()) {
        for asset in assets {
            let name = json_str(asset, "name");
            if !name.to_ascii_lowercase().ends_with("_setup.exe") {
                continue;
            }
            info.setup_url = json_str(asset, "browser_download_url");
            info.setup_size = asset.get("size").and_then(|v| v.as_i64()).unwrap_or(0);
            // GitHub Release asset 的 `digest` 形如 `sha256:<64 hex>`
            if let Some(h) = asset.get("digest").and_then(|v| v.as_str()).and_then(normalize_sha256) {
                info.setup_sha256 = h;
            }
            break;
        }
    }
    if info.setup_url.is_empty() {
        None
    } else {
        info.checksum_url = checksum_url_for_tag(&info.tag).unwrap_or_default();
        Some(info)
    }
}

fn xml_tag_value(xml: &str, tag: &str) -> String {
    let open = format!("<{tag}");
    let Some(start) = xml.find(&open) else {
        return String::new();
    };
    let rest = &xml[start..];
    let Some(gt) = rest.find('>') else {
        return String::new();
    };
    let after = &rest[gt + 1..];
    let close = format!("</{tag}>");
    let Some(end) = after.find(&close) else {
        return String::new();
    };
    after[..end].trim().to_string()
}

fn xml_unescape(s: &str) -> String {
    s.replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
}

fn percent_encode(s: &str) -> String {
    let mut out = String::new();
    for b in s.as_bytes() {
        if b.is_ascii_alphanumeric() || matches!(*b, b'-' | b'_' | b'.' | b'~') {
            out.push(*b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn parse_atom_release(xml: &str) -> Option<ReleaseInfo> {
    let Some(entry_pos) = xml.find("<entry") else {
        return None;
    };
    let entry = &xml[entry_pos..];
    let entry = match entry.find("</entry>") {
        Some(e) => &entry[..e],
        None => entry,
    };
    // 取第一个 link href
    let link_pos = entry.find("<link")?;
    let link_tail = &entry[link_pos..];
    let href_pos = link_tail.find("href=\"")? + 6;
    let href_end = link_tail[href_pos..].find('"')? + href_pos;
    let link = xml_unescape(&link_tail[href_pos..href_end]);
    const MARKER: &str = "/releases/tag/";
    let idx = link.to_ascii_lowercase().rfind(MARKER)?;
    let tag = link[idx + MARKER.len()..].to_string();
    if tag.is_empty() {
        return None;
    }
    let tag = percent_decode(&tag);
    let file_name = format!("JiaoLongControl-{tag}_Setup.exe");
    let setup_url = format!(
        "{SETUP_DOWNLOAD_BASE}{}/{}",
        percent_encode(&tag),
        percent_encode(&file_name)
    );
    let title = xml_unescape(&xml_tag_value(entry, "title"));
    let checksum_url = checksum_url_for_tag(&tag).unwrap_or_default();
    Some(ReleaseInfo {
        name: if title.is_empty() { tag.clone() } else { title },
        tag,
        notes: String::new(),
        published_at: xml_tag_value(entry, "updated"),
        setup_url,
        setup_size: 0,
        setup_sha256: String::new(),
        checksum_url,
    })
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let hex = |b: u8| -> Option<u8> {
        match b {
            b'0'..=b'9' => Some(b - b'0'),
            b'a'..=b'f' => Some(b - b'a' + 10),
            b'A'..=b'F' => Some(b - b'A' + 10),
            _ => None,
        }
    };
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(a), Some(b)) = (hex(bytes[i + 1]), hex(bytes[i + 2])) {
                out.push(a * 16 + b);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).to_string()
}

/// 并行探测 API / Atom（含镜像），返回首个可用 Release。
pub fn fetch_latest() -> Option<ReleaseInfo> {
    let urls: [(&str, bool); 4] = [
        (REPO_API_URL, true),
        (&format!("{MIRROR_PREFIX}{REPO_API_URL}"), true),
        (ATOM_URL, false),
        (&format!("{MIRROR_PREFIX}{ATOM_URL}"), false),
    ];
    let mut handles = Vec::new();
    for (url, is_api) in urls {
        let url = url.to_string();
        handles.push(std::thread::spawn(move || -> Option<ReleaseInfo> {
            let text = http_get_text(&url, 4500).ok()?;
            if is_api {
                parse_api_release(&text)
            } else {
                parse_atom_release(&text)
            }
        }));
    }
    let mut results: [Option<ReleaseInfo>; 4] = [None, None, None, None];
    for (i, h) in handles.into_iter().enumerate() {
        results[i] = h.join().ok().flatten();
    }
    // 优先 API 直连 > API 镜像 > Atom 直连 > Atom 镜像；但同等优先级下优先带 digest 的源
    // （API 响应含 sha256 digest 时可直接校验，Atom 只能退化为下载 SHA256SUMS）。
    let mut fallback: Option<ReleaseInfo> = None;
    for info in results.into_iter().flatten() {
        if !info.setup_sha256.is_empty() {
            return Some(info);
        }
        if fallback.is_none() {
            fallback = Some(info);
        }
    }
    fallback
}

// ===== 版本比较（对齐 AppVersion）=====

fn parse_version_parts(s: &str) -> (Vec<u64>, u32) {
    let mut text = s.trim().to_string();
    if text.starts_with('v') || text.starts_with('V') {
        text = text[1..].to_string();
    }
    let mut suffix = 3u32;
    if let Some(dot) = text.rfind('.') {
        let last = &text[dot + 1..];
        if last == "A" {
            suffix = 1;
            text.truncate(dot);
        } else if last == "B" {
            suffix = 2;
            text.truncate(dot);
        }
    }
    let mut parts = Vec::new();
    let mut ok = true;
    for p in text.split('.') {
        match p.parse::<u64>() {
            Ok(v) => parts.push(v),
            Err(_) => {
                ok = false;
                break;
            }
        }
    }
    while parts.len() < 4 {
        parts.push(0);
    }
    if !ok {
        parts = vec![0, 0, 0, 0];
    }
    (parts, suffix)
}

pub fn is_newer(latest: &str, current: &str) -> bool {
    let (a, sa) = parse_version_parts(latest);
    let (b, sb) = parse_version_parts(current);
    if a != b {
        return a > b;
    }
    sa > sb
}

// ===== 控制器状态 =====

#[derive(Debug, Clone)]
struct Progress {
    state: String,
    downloaded: u64,
    total: u64,
    message: String,
}

impl Default for Progress {
    fn default() -> Self {
        Self {
            state: "idle".into(),
            downloaded: 0,
            total: 0,
            message: String::new(),
        }
    }
}

struct UpdateState {
    latest: Option<ReleaseInfo>,
    installing: bool,
    progress: Progress,
}

fn state() -> &'static Mutex<UpdateState> {
    static ST: OnceLock<Mutex<UpdateState>> = OnceLock::new();
    ST.get_or_init(|| {
        Mutex::new(UpdateState {
            latest: None,
            installing: false,
            progress: Progress::default(),
        })
    })
}

fn lock_state() -> std::sync::MutexGuard<'static, UpdateState> {
    state().lock().unwrap_or_else(|e| e.into_inner())
}

pub fn version(current: &str) -> (String, Value) {
    ("获取成功".to_string(), json!(current))
}

pub fn get_install_progress() -> (String, Value) {
    let st = lock_state();
    let p = &st.progress;
    let percent = if p.total > 0 {
        ((100.0 * p.downloaded as f64 / p.total as f64) * 10.0).round() / 10.0
    } else {
        0.0
    };
    (
        "获取成功".to_string(),
        json!({
            "State": p.state,
            "Downloaded": p.downloaded,
            "Total": p.total,
            "Percent": percent.min(100.0),
            "Message": p.message,
        }),
    )
}

pub fn check(current_version: &str) -> Result<(String, Value), String> {
    let info = fetch_latest();
    match info {
        None => Ok((
            "无法获取更新信息 (网络或 Release 附件缺失)".to_string(),
            json!({
                "HasUpdate": false,
                "Current": current_version,
                "Latest": "",
                "Notes": "",
                "SizeMb": 0.0,
                "PublishedAt": "",
                "Reachable": false,
            }),
        )),
        Some(info) => {
            let has_update = is_newer(&info.tag, current_version);
            {
                let mut st = lock_state();
                st.latest = if has_update { Some(info.clone()) } else { None };
            }
            let msg = if has_update {
                format!("发现新版本 {}", info.tag)
            } else {
                "已是最新版本".to_string()
            };
            Ok((
                msg,
                json!({
                    "HasUpdate": has_update,
                    "Current": current_version,
                    "Latest": info.tag,
                    "Notes": info.notes,
                    "SizeMb": (info.setup_size as f64 / 1_048_576.0 * 100.0).round() / 100.0,
                    "PublishedAt": info.published_at,
                    "Reachable": true,
                }),
            ))
        }
    }
}

/// 解析本次更新的安装包 SHA256：优先 API digest；否则下载 Release 附带的 SHA256SUMS 清单解析；
/// 都拿不到则失败关闭（Err），绝不裸下载执行安装包。
fn resolve_expected_sha256(info: &ReleaseInfo) -> Result<String, String> {
    if let Some(h) = normalize_sha256(&info.setup_sha256) {
        return Ok(h);
    }
    if !info.checksum_url.is_empty() {
        // 清单 URL 只允许本仓库 Releases 域名（防 SSRF / 任意 URL 注入）
        if !is_allowed_release_url(&info.checksum_url) {
            return Err("无法获取更新包校验值".to_string());
        }
        if let Ok(text) = http_get_text_limited(&info.checksum_url, 6000, MAX_CHECKSUM_BYTES) {
            if let Some(h) = parse_sha256_manifest(&text, "_Setup.exe") {
                return Ok(h);
            }
        }
    }
    Err("无法获取更新包校验值".to_string())
}

pub fn install(use_mirror: bool) -> Result<(String, Value), String> {
    let info = {
        let st = lock_state();
        let Some(info) = st.latest.clone() else {
            return Err("没有可安装的更新, 请先检查更新".to_string());
        };
        if info.setup_url.is_empty() {
            return Err("没有可安装的更新, 请先检查更新".to_string());
        }
        if st.installing {
            return Err("正在安装中, 请稍候".to_string());
        }
        info
    };
    // 下载地址必须属于本仓库 Releases（API 被篡改时不做任意 URL 下载）
    if !is_allowed_release_url(&info.setup_url) {
        return Err("更新下载地址无效（不属于本仓库 Releases）".to_string());
    }
    // 下载开始前解析校验值；拿不到直接失败，不进入 downloading 状态
    let expected_sha256 = resolve_expected_sha256(&info)?;
    let url = if use_mirror {
        format!("{MIRROR_PREFIX}{}", info.setup_url)
    } else {
        info.setup_url.clone()
    };
    if !is_allowed_release_url(&url) {
        return Err("更新下载地址无效（不属于本仓库 Releases）".to_string());
    }
    {
        let mut st = lock_state();
        if st.installing {
            return Err("正在安装中, 请稍候".to_string());
        }
        st.installing = true;
        st.progress = Progress {
            state: "downloading".into(),
            downloaded: 0,
            total: info.setup_size.max(0) as u64,
            message: String::new(),
        };
    }
    std::thread::spawn(move || {
        download_and_run(&url, &expected_sha256);
    });
    Ok((
        if use_mirror {
            "已开始通过镜像下载更新, 完成后程序会自动重启".to_string()
        } else {
            "已开始下载更新, 完成后程序会自动重启".to_string()
        },
        Value::Null,
    ))
}

fn set_progress(f: impl FnOnce(&mut Progress)) {
    let mut st = lock_state();
    f(&mut st.progress);
}

// ===== 纯 Rust SHA-256（FIPS 180-4，无第三方依赖）=====

const SHA256_K: [u32; 64] = [
    0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
    0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
    0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
    0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
    0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
    0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
    0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
    0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
];

struct Sha256 {
    state: [u32; 8],
    buf: [u8; 64],
    buf_len: usize,
    total: u64,
}

impl Sha256 {
    fn new() -> Self {
        Self {
            state: [
                0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
                0x5be0cd19,
            ],
            buf: [0u8; 64],
            buf_len: 0,
            total: 0,
        }
    }

    fn compress(state: &mut [u32; 8], block: &[u8; 64]) {
        let mut w = [0u32; 64];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([
                block[i * 4],
                block[i * 4 + 1],
                block[i * 4 + 2],
                block[i * 4 + 3],
            ]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = *state;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let t1 = h
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(SHA256_K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(maj);
            h = g;
            g = f;
            f = e;
            e = d.wrapping_add(t1);
            d = c;
            c = b;
            b = a;
            a = t1.wrapping_add(t2);
        }
        state[0] = state[0].wrapping_add(a);
        state[1] = state[1].wrapping_add(b);
        state[2] = state[2].wrapping_add(c);
        state[3] = state[3].wrapping_add(d);
        state[4] = state[4].wrapping_add(e);
        state[5] = state[5].wrapping_add(f);
        state[6] = state[6].wrapping_add(g);
        state[7] = state[7].wrapping_add(h);
    }

    fn update(&mut self, mut data: &[u8]) {
        self.total = self.total.wrapping_add(data.len() as u64);
        if self.buf_len > 0 {
            let take = (64 - self.buf_len).min(data.len());
            self.buf[self.buf_len..self.buf_len + take].copy_from_slice(&data[..take]);
            self.buf_len += take;
            data = &data[take..];
            if self.buf_len == 64 {
                let block = self.buf;
                Self::compress(&mut self.state, &block);
                self.buf_len = 0;
            }
        }
        while data.len() >= 64 {
            let block: [u8; 64] = data[..64].try_into().expect("64 bytes");
            Self::compress(&mut self.state, &block);
            data = &data[64..];
        }
        if !data.is_empty() {
            self.buf[..data.len()].copy_from_slice(data);
            self.buf_len = data.len();
        }
    }

    fn finish(mut self) -> [u8; 32] {
        let bit_len = self.total.wrapping_mul(8);
        self.buf[self.buf_len] = 0x80;
        self.buf_len += 1;
        if self.buf_len > 56 {
            let mut block = self.buf;
            for b in block[self.buf_len..].iter_mut() {
                *b = 0;
            }
            Self::compress(&mut self.state, &block);
            self.buf_len = 0;
        }
        let mut block = self.buf;
        for b in block[self.buf_len..56].iter_mut() {
            *b = 0;
        }
        block[56..64].copy_from_slice(&bit_len.to_be_bytes());
        Self::compress(&mut self.state, &block);
        let mut out = [0u8; 32];
        for (i, v) in self.state.iter().enumerate() {
            out[i * 4..i * 4 + 4].copy_from_slice(&v.to_be_bytes());
        }
        out
    }

    fn finish_hex(self) -> String {
        let digest = self.finish();
        let mut s = String::with_capacity(64);
        for b in digest {
            use std::fmt::Write as _;
            let _ = write!(&mut s, "{b:02x}");
        }
        s
    }
}

fn download_and_run(url: &str, expected_sha256: &str) {
    let result = (|| -> Result<String, String> {
        // 双重保险：校验值缺失/非法、URL 非本仓库 Releases 时直接失败关闭
        let expected = normalize_sha256(expected_sha256)
            .ok_or_else(|| "无法获取更新包校验值".to_string())?;
        if !is_allowed_release_url(url) {
            return Err("更新下载地址无效（不属于本仓库 Releases）".to_string());
        }
        let dir = std::env::temp_dir().join("JiaoLongControl-update");
        std::fs::create_dir_all(&dir).map_err(|e| format!("创建更新目录失败: {e}"))?;
        let file = dir.join("JiaoLongControl-Setup.exe");
        let h = open_request(url, 30000)?;
        let outcome = (|| -> Result<String, String> {
            send_and_receive(h)?;
            let total = content_length(h);
            if total > MAX_SETUP_BYTES {
                return Err(format!(
                    "安装包体积异常（{total} 字节，超过 {} MB 上限）",
                    MAX_SETUP_BYTES / 1_048_576
                ));
            }
            if total > 0 {
                set_progress(|p| p.total = total);
            }
            let mut out = std::fs::File::create(&file).map_err(|e| format!("创建更新文件失败: {e}"))?;
            use std::io::Write;
            let mut hasher = Sha256::new();
            let mut buf = [0u8; 81920];
            let mut done = 0u64;
            loop {
                let n = read_chunk(h, &mut buf)?;
                if n == 0 {
                    break;
                }
                done += n as u64;
                if done > MAX_SETUP_BYTES {
                    return Err(format!(
                        "安装包体积异常（超过 {} MB 上限）",
                        MAX_SETUP_BYTES / 1_048_576
                    ));
                }
                hasher.update(&buf[..n]);
                out.write_all(&buf[..n]).map_err(|e| format!("写入更新文件失败: {e}"))?;
                set_progress(|p| p.downloaded = done);
            }
            out.flush().map_err(|e| format!("写入更新文件失败: {e}"))?;
            drop(out);
            let actual = hasher.finish_hex();
            if actual != expected {
                return Err(format!(
                    "更新包 SHA256 校验失败（期望 {expected}，实际 {actual}）"
                ));
            }
            Ok(file.to_string_lossy().to_string())
        })();
        close_request(h);
        let file_path = match outcome {
            Ok(p) => p,
            Err(e) => {
                // 校验失败/下载中断：删除半截或未通过校验的文件，绝不保留可执行安装包
                let _ = std::fs::remove_file(&file);
                return Err(e);
            }
        };
        let meta = std::fs::metadata(&file_path).map_err(|e| format!("读取安装包信息失败: {e}"))?;
        if meta.len() < 1024 * 1024 {
            let _ = std::fs::remove_file(&file_path);
            return Err("安装包体积异常, 可能下载被拦截".to_string());
        }
        set_progress(|p| {
            p.state = "launching".into();
            p.downloaded = meta.len();
            if p.total == 0 {
                p.total = meta.len();
            }
        });
        let args = format!(
            "/c ping 127.0.0.1 -n 3 >nul & \"{}\" /SILENT /SUPPRESSMSGBOXES /NORESTART /CLOSEAPPLICATIONS /FORCECLOSEAPPLICATIONS",
            file_path.replace('"', "")
        );
        let spawn = || {
            Command::new("cmd.exe")
                .args(["/c", args.as_str()])
                .creation_flags(CREATE_NO_WINDOW | CREATE_BREAKAWAY_FROM_JOB)
                .spawn()
        };
        let _child = spawn().or_else(|_| {
            Command::new("cmd.exe")
                .args(["/c", args.as_str()])
                .creation_flags(CREATE_NO_WINDOW)
                .spawn()
        }).map_err(|e| format!("启动安装程序失败: {e}"))?;
        // 让宿主（主窗口）在 1s 巡检中看到标记并退出，避免单实例 Mutex 拦下新版本；
        // 写入失败必须报错，否则安装包已启动但宿主不会退出（或状态永久停在 launching）
        let host_dir = std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(|d| d.to_path_buf()))
            .unwrap_or_else(|| dir.clone());
        std::fs::write(host_dir.join("update-pending"), "1")
            .map_err(|e| format!("写入更新标记失败: {e}"))?;
        Ok(String::new())
    })();
    if let Err(e) = result {
        let mut st = lock_state();
        st.installing = false;
        st.progress.state = "error".to_string();
        st.progress.message = e;
    }
}

/// 供宿主轮询的标记文件保留：install 完成后由 Bridge 删除。
pub fn update_pending_path() -> std::path::PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.to_path_buf()))
        .unwrap_or_else(|| std::path::PathBuf::from("."))
        .join("update-pending")
}

#[allow(dead_code)]
fn _silence_unused() -> (AtomicBool, Duration, Arc<Mutex<()>>) {
    (AtomicBool::new(false), Duration::from_secs(1), Arc::new(Mutex::new(())))
}


#[cfg(test)]
mod audit_tests {
    use super::*;

    #[test]
    fn percent_decode_is_utf8_boundary_safe() {
        assert_eq!(percent_decode("%E4%B8%AD%E6%96%87"), "中文");
        assert_eq!(percent_decode("%25"), "%");
        assert_eq!(percent_decode("%"), "%");
        assert_eq!(percent_decode("%ZZ"), "%ZZ");
        // 以往用 &str 字节切片会 panic 的输入
        assert_eq!(percent_decode("%€"), "%€");
        assert_eq!(percent_decode("a%é"), "a%é");
        assert_eq!(percent_decode("x%2"), "x%2");
    }

    #[test]
    fn sha256_matches_known_vectors() {
        let hex = |data: &[u8]| {
            let mut h = Sha256::new();
            h.update(data);
            h.finish_hex()
        };
        assert_eq!(
            hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(
            hex(b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"),
            "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1"
        );
        // 流式分块与一次性结果一致（跨块边界 55/56/64 字节附近）
        let data: Vec<u8> = (0..200_000u32).map(|i| (i * 31 + 7) as u8).collect();
        let one_shot = hex(&data);
        for chunk in [1usize, 7, 55, 56, 63, 64, 65, 1000] {
            let mut h = Sha256::new();
            for part in data.chunks(chunk) {
                h.update(part);
            }
            assert_eq!(h.finish_hex(), one_shot, "chunk={chunk}");
        }
    }

    #[test]
    fn release_urls_and_manifest_parse() {
        let manifest_url = checksum_url_for_tag("v10.21.16.83").unwrap();
        assert_eq!(
            manifest_url,
            "https://github.com/YFantasyXX/JiaolongControl-F/releases/download/v10.21.16.83/SHA256SUMS-v10.21.16.83.txt"
        );
        assert!(is_allowed_release_url(&manifest_url));
        assert!(is_allowed_release_url(&format!("{MIRROR_PREFIX}{manifest_url}")));
        assert!(!is_allowed_release_url("https://evil.example/Setup.exe"));
        assert!(!is_allowed_release_url(
            "http://github.com/YFantasyXX/JiaolongControl-F/releases/download/v1/a.exe"
        ));
        assert!(!is_allowed_release_url(
            "https://github.com/YFantasyXX/JiaolongControl-F/releases/download/v1/../../a.exe"
        ));
        assert!(!is_allowed_release_url(&format!(
            "{MIRROR_PREFIX}https://evil.example/Setup.exe"
        )));
        assert!(checksum_url_for_tag("bad/tag").is_none());
        assert!(checksum_url_for_tag("").is_none());

        let zip_hash = "a".repeat(64);
        let setup_hash = "0123456789abcdef".repeat(4);
        let text = format!(
            "\u{feff}{zip_hash}  JiaoLongControl-v10.21.16.83-full.zip  (5.26 MB)\r\n{setup_hash}  JiaoLongControl-v10.21.16.83_Setup.exe  (6.38 MB)\r\n"
        );
        assert_eq!(parse_sha256_manifest(&text, "_Setup.exe"), Some(setup_hash.clone()));
        assert_eq!(parse_sha256_manifest(&text, "-full.zip"), Some(zip_hash));
        assert_eq!(parse_sha256_manifest("<html>404</html>", "_Setup.exe"), None);
        assert_eq!(normalize_sha256(&format!("sha256:{setup_hash}")), Some(setup_hash.clone()));
        assert_eq!(normalize_sha256("not-a-hash"), None);
    }

    #[test]
    fn api_and_atom_release_carry_sha256_sources() {
        let h = "0123456789abcdef".repeat(4);
        let setup_url = "https://github.com/YFantasyXX/JiaolongControl-F/releases/download/v10.21.16.83/JiaoLongControl-v10.21.16.83_Setup.exe";
        let json_text = format!(
            r#"{{"tag_name":"v10.21.16.83","name":"JiaoLongControl 10.21.16.83","body":"notes","published_at":"2026-01-01T00:00:00Z","assets":[{{"name":"JiaoLongControl-v10.21.16.83-full.zip","browser_download_url":"https://github.com/YFantasyXX/JiaolongControl-F/releases/download/v10.21.16.83/JiaoLongControl-v10.21.16.83-full.zip","size":1,"digest":"sha256:{}"}},{{"name":"JiaoLongControl-v10.21.16.83_Setup.exe","browser_download_url":"{setup_url}","size":6690000,"digest":"sha256:{h}"}}]}}"#,
            "f".repeat(64)
        );
        let info = parse_api_release(&json_text).unwrap();
        assert_eq!(info.setup_sha256, h);
        assert_eq!(info.setup_url, setup_url);
        assert!(info.checksum_url.ends_with("/v10.21.16.83/SHA256SUMS-v10.21.16.83.txt"));

        // API 未提供 digest 时 setup_sha256 为空，但保留 checksum_url 供回退下载清单
        let json2 = json_text.replace(&format!(",\"digest\":\"sha256:{h}\""), "");
        let info2 = parse_api_release(&json2).unwrap();
        assert!(info2.setup_sha256.is_empty());
        assert!(is_allowed_release_url(&info2.checksum_url));

        let xml = r#"<feed><entry><title>JiaoLongControl 10.21.16.83</title><updated>2026-01-01T00:00:00Z</updated><link rel="alternate" type="text/html" href="https://github.com/YFantasyXX/JiaolongControl-F/releases/tag/v10.21.16.83"/></entry></feed>"#;
        let atom = parse_atom_release(xml).unwrap();
        assert_eq!(atom.tag, "v10.21.16.83");
        assert!(atom.setup_sha256.is_empty());
        assert!(atom.checksum_url.ends_with("/v10.21.16.83/SHA256SUMS-v10.21.16.83.txt"));
        assert!(is_allowed_release_url(&atom.setup_url));
    }
}
