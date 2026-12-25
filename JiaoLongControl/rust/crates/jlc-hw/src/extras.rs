//! 其余后端的 Rust 移植：系统概览、外链打开、开机自启（schtasks）、
//! 运行记录导出/配置备份恢复（tar.exe zip）、键盘渐变灯（对齐 C# KeyboardGradientController）。

#![allow(non_snake_case)]

use crate::config;
use crate::{cpu, ec, firmware, nvml, sys, win};
use serde_json::{json, Value};
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

fn run_hidden(program: &str, args: &[&str]) -> Result<std::process::Output, String> {
    use std::os::windows::process::CommandExt;
    Command::new(program)
        .args(args)
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map_err(|e| format!("启动 {program} 失败: {e}"))
}

fn exe_path_string() -> String {
    std::env::current_exe()
        .map(|p| p.to_string_lossy().to_string())
        .unwrap_or_default()
}

fn exe_dir() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.to_path_buf()))
        .unwrap_or_else(|| PathBuf::from("."))
}

fn config_dir() -> PathBuf {
    let mut p = config::config_path();
    p.pop();
    if p.as_os_str().is_empty() {
        PathBuf::from(".")
    } else {
        p
    }
}

// ===== 系统概览 =====

pub fn system_overview() -> Value {
    let cpu_name = {
        let n = cpu::identity().name;
        let n = n.trim().to_string();
        if n.is_empty() { "Unknown CPU".to_string() } else { n }
    };
    let gpu_name = nvml::global()
        .ok()
        .and_then(|n| n.device_name(0).ok())
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "Unknown GPU".to_string());
    let os_version = crate::wmi::with_session("root\\cimv2", |w| {
        let rows = w.query("SELECT Caption FROM Win32_OperatingSystem", &["Caption"])?;
        Ok(rows.first().map(|r| r.text("Caption")).unwrap_or_default())
    })
    .ok()
    .map(|s| {
        s.trim()
            .trim_start_matches("Microsoft")
            .trim()
            .to_string()
    })
    .filter(|s| !s.is_empty())
    .unwrap_or_else(|| "Unknown OS".to_string());

    // 内存: 总容量 (GB, 四舍五入) + 标称频率（内存条 WMI 缓存）
    let mem = sys::memory();
    let total_gb = ((mem.total_bytes as f64) / (1024.0 * 1024.0 * 1024.0)).round() as u64;
    let speed = crate::hwinfo::memory_modules()
        .first()
        .map(|m| m.speed_mhz)
        .unwrap_or(0);
    let memory_info = if total_gb > 0 {
        let mut s = format!("{total_gb}GB");
        if speed > 0 {
            s.push_str(&format!(" {speed}MHz"));
        }
        s
    } else {
        "Unknown Memory".to_string()
    };

    json!({
        "CpuName": cpu_name,
        "GpuName": gpu_name,
        "OsVersion": os_version,
        "MemoryInfo": memory_info,
    })
}

// ===== 外部链接 =====

pub fn open_url(url: &str) -> Result<(), String> {
    let u = url.trim();
    if u.is_empty() {
        return Err("无效的链接地址".to_string());
    }
    let lower = u.to_ascii_lowercase();
    if !lower.starts_with("http://") && !lower.starts_with("https://") {
        return Err("无效的链接地址".to_string());
    }
    let w = win::to_wide(u);
    let op = win::to_wide("open");
    let rc = unsafe {
        win::ShellExecuteW(
            std::ptr::null_mut(),
            op.as_ptr(),
            w.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            1, // SW_SHOWNORMAL
        )
    };
    // 返回值 > 32 表示成功
    if (rc as usize) > 32 {
        Ok(())
    } else {
        Err(format!("打开浏览器失败 (ShellExecute={})", rc as usize))
    }
}

// ===== 开机自启（计划任务，对齐 AutoStartController：登录后延迟 10s、最高权限、--boot） =====

const TASK_NAME: &str = "JiaoLongControl";

pub fn autostart_enable() -> Result<(), String> {
    let exe = exe_path_string();
    if exe.is_empty() || !exe.to_ascii_lowercase().ends_with(".exe") {
        return Err("无法定位程序路径, 开机自启未启用".to_string());
    }
    let tr = format!("\"{exe}\" --boot");
    let out = run_hidden(
        "schtasks",
        &[
            "/Create",
            "/TN",
            TASK_NAME,
            "/TR",
            &tr,
            "/SC",
            "ONLOGON",
            "/RL",
            "HIGHEST",
            "/DELAY",
            "0000:10",
            "/F",
        ],
    )?;
    if out.status.success() {
        Ok(())
    } else {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
        let detail = if stderr.is_empty() { stdout } else { stderr };
        if detail.contains("拒绝访问") || detail.to_ascii_lowercase().contains("access is denied") {
            Err("启用开机自启失败：需要管理员权限".to_string())
        } else {
            Err(format!("启用开机自启失败：{detail}"))
        }
    }
}

pub fn autostart_disable() -> Result<(), String> {
    let out = run_hidden("schtasks", &["/Delete", "/TN", TASK_NAME, "/F"])?;
    // 任务本来不存在时也视为成功
    let msg = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    if out.status.success() || msg.contains("找不到") || msg.to_ascii_lowercase().contains("cannot find") {
        Ok(())
    } else {
        Err(format!("关闭开机自启失败：{}", msg.trim()))
    }
}

pub fn autostart_is_enabled() -> bool {
    let exe = exe_path_string();
    if exe.is_empty() {
        return false;
    }
    let Ok(out) = run_hidden("schtasks", &["/Query", "/TN", TASK_NAME, "/XML"]) else {
        return false;
    };
    if !out.status.success() {
        return false;
    }
    let xml = String::from_utf8_lossy(&out.stdout);
    xml.contains(&exe) || xml.contains(&exe.replace('\\', "\\\\"))
}


// ===== Win32 文件对话框（GetOpenFileNameW / GetSaveFileNameW）=====

#[repr(C)]
struct OpenFileNameW {
    l_struct_size: u32,
    hwnd_owner: *mut std::ffi::c_void,
    h_instance: *mut std::ffi::c_void,
    lpstr_filter: *const u16,
    lpstr_custom_filter: *mut u16,
    n_max_cust_filter: u32,
    n_filter_index: u32,
    lpstr_file: *mut u16,
    n_max_file: u32,
    lpstr_file_title: *mut u16,
    n_max_file_title: u32,
    lpstr_initial_dir: *const u16,
    lpstr_title: *const u16,
    flags: u32,
    n_file_offset: u16,
    n_file_extension: u16,
    lpstr_def_ext: *const u16,
    l_cust_data: isize,
    lpfn_hook: usize,
    lp_template_name: *const u16,
    pv_reserved: *mut std::ffi::c_void,
    dw_reserved: u32,
    flags_ex: u32,
}

#[link(name = "comdlg32")]
extern "system" {
    fn GetOpenFileNameW(ofn: *mut OpenFileNameW) -> i32;
    fn GetSaveFileNameW(ofn: *mut OpenFileNameW) -> i32;
    fn GetForegroundWindow() -> *mut std::ffi::c_void;
}

fn file_dialog(save: bool, title: &str, filter_pairs: &[(&str, &str)], default_name: &str, default_ext: &str) -> Option<String> {
    const OFN_EXPLORER: u32 = 0x0008_0000;
    const OFN_FILEMUSTEXIST: u32 = 0x0000_1000;
    const OFN_PATHMUSTEXIST: u32 = 0x0000_0800;
    const OFN_OVERWRITEPROMPT: u32 = 0x0000_0002;
    const OFN_NOCHANGEDIR: u32 = 0x0000_0008;
    const OFN_HIDEREADONLY: u32 = 0x0000_0004;

    let mut filter: Vec<u16> = Vec::new();
    for (label, pattern) in filter_pairs {
        filter.extend(win::to_wide(label));
        filter.pop(); // 去掉结尾 NUL，用分隔 NUL
        filter.push(0);
        filter.extend(win::to_wide(pattern));
        filter.pop();
        filter.push(0);
    }
    filter.push(0);
    let title_w = win::to_wide(title);
    let ext_w = win::to_wide(default_ext);
    let mut file_buf = vec![0u16; 2048];
    if !default_name.is_empty() {
        let nw: Vec<u16> = default_name.encode_utf16().collect();
        let n = nw.len().min(file_buf.len() - 1);
        file_buf[..n].copy_from_slice(&nw[..n]);
    }
    let mut ofn = OpenFileNameW {
        l_struct_size: std::mem::size_of::<OpenFileNameW>() as u32,
        hwnd_owner: unsafe { GetForegroundWindow() },
        h_instance: std::ptr::null_mut(),
        lpstr_filter: filter.as_ptr(),
        lpstr_custom_filter: std::ptr::null_mut(),
        n_max_cust_filter: 0,
        n_filter_index: 1,
        lpstr_file: file_buf.as_mut_ptr(),
        n_max_file: file_buf.len() as u32,
        lpstr_file_title: std::ptr::null_mut(),
        n_max_file_title: 0,
        lpstr_initial_dir: std::ptr::null(),
        lpstr_title: title_w.as_ptr(),
        flags: OFN_EXPLORER
            | OFN_PATHMUSTEXIST
            | OFN_NOCHANGEDIR
            | OFN_HIDEREADONLY
            | if save { OFN_OVERWRITEPROMPT } else { OFN_FILEMUSTEXIST },
        n_file_offset: 0,
        n_file_extension: 0,
        lpstr_def_ext: ext_w.as_ptr(),
        l_cust_data: 0,
        lpfn_hook: 0,
        lp_template_name: std::ptr::null(),
        pv_reserved: std::ptr::null_mut(),
        dw_reserved: 0,
        flags_ex: 0,
    };
    let ok = unsafe {
        if save {
            GetSaveFileNameW(&mut ofn)
        } else {
            GetOpenFileNameW(&mut ofn)
        }
    };
    if ok == 0 {
        return None;
    }
    let end = file_buf.iter().position(|&c| c == 0).unwrap_or(file_buf.len());
    Some(String::from_utf16_lossy(&file_buf[..end]))
}

/// 另存为对话框；取消返回 None。
pub fn save_file_dialog(title: &str, default_name: &str, default_ext: &str) -> Option<String> {
    file_dialog(
        true,
        title,
        &[("JSON 配置 (*.json)", "*.json")],
        default_name,
        default_ext,
    )
}

/// 打开文件对话框；取消返回 None。
pub fn open_file_dialog(title: &str) -> Option<String> {
    file_dialog(
        false,
        title,
        &[
            ("JSON 配置 (*.json)", "*.json"),
            ("所有文件 (*.*)", "*.*"),
        ],
        "",
        "json",
    )
}

// ===== 运行记录导出 / 配置备份恢复 =====

const MAX_CSV_BYTES: usize = 8 * 1024 * 1024;
const MAX_BACKUPS: usize = 12;
const BACKUP_ENTRIES: [&str; 2] = ["config.yaml", "adaptive-fan.json"];

fn sanitize_name(name: &str) -> String {
    name.chars()
        .filter(|c| !matches!(c, '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|') && !c.is_control())
        .collect::<String>()
        .trim()
        .to_string()
}

fn stamp_now() -> String {
    let ms = win::now_unix_ms();
    let s = win::format_local_datetime(ms); // yyyy-MM-dd HH:mm:ss
    let digits: String = s
        .chars()
        .filter(|c| c.is_ascii_digit())
        .collect::<String>();
    if digits.len() >= 14 {
        format!("{}-{}", &digits[0..8], &digits[8..14])
    } else {
        digits
    }
}

/// 导出 CSV 到 <程序目录>/exports（UTF-8 BOM，Excel 直接打开中文不乱码）。返回文件路径。
pub fn export_csv(file_name: &str, content: &str) -> Result<String, String> {
    if content.trim().is_empty() {
        return Err("没有可导出的数据".to_string());
    }
    if content.len() > MAX_CSV_BYTES {
        return Err("数据超过 8MB 上限，请缩小时间窗后再导出".to_string());
    }
    let mut safe = sanitize_name(file_name);
    if safe.is_empty() {
        safe = "runtime-history".to_string();
    }
    if !safe.to_ascii_lowercase().ends_with(".csv") {
        safe.push_str(".csv");
    }
    let dir = exe_dir().join("exports");
    std::fs::create_dir_all(&dir).map_err(|e| format!("导出失败: {e}"))?;
    let path = dir.join(format!("{}-{}.csv", safe.trim_end_matches(".csv"), stamp_now()));
    let mut bytes = Vec::with_capacity(content.len() + 3);
    bytes.extend_from_slice(&[0xEF, 0xBB, 0xBF]);
    bytes.extend_from_slice(content.as_bytes());
    std::fs::write(&path, bytes).map_err(|e| format!("导出失败: {e}"))?;
    Ok(path.to_string_lossy().to_string())
}

fn backup_dir() -> PathBuf {
    exe_dir().join("backups")
}

/// 创建配置备份 zip（<程序目录>/backups/JiaoLongControl-config-<stamp>.zip，仅保留最近 12 份）。
/// 写一份诊断报告到 <程序目录>/exports/diagnostics-<stamp>.txt，返回路径。
pub fn export_diagnostics(content: &str) -> Result<String, String> {
    let dir = exe_dir().join("exports");
    std::fs::create_dir_all(&dir).map_err(|e| format!("诊断报告目录创建失败: {e}"))?;
    let path = dir.join(format!("diagnostics-{}.txt", stamp_now()));
    std::fs::write(&path, content.as_bytes()).map_err(|e| format!("诊断报告写入失败: {e}"))?;
    Ok(path.to_string_lossy().to_string())
}

/// 配置/诊断导出目录（RPC 导入导出只允许落在此目录内）
pub fn exports_dir() -> std::path::PathBuf {
    exe_dir().join("exports")
}

pub fn create_backup() -> Result<Value, String> {
    let dir = backup_dir();
    std::fs::create_dir_all(&dir).map_err(|e| format!("备份失败: {e}"))?;
    let cfg_dir = config_dir();
    let mut args: Vec<String> = vec![
        "-a".into(),
        "-cf".into(),
        dir.join(format!("JiaoLongControl-config-{}.zip", stamp_now()))
            .to_string_lossy()
            .to_string(),
        "-C".into(),
        cfg_dir.to_string_lossy().to_string(),
    ];
    let mut added = 0;
    for name in BACKUP_ENTRIES {
        if cfg_dir.join(name).exists() {
            args.push(name.to_string());
            added += 1;
        }
    }
    if added == 0 {
        return Err("没有找到可备份的配置文件".to_string());
    }
    let arg_refs: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
    let out = run_hidden("tar.exe", &arg_refs)?;
    if !out.status.success() {
        let msg = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        return Err(format!("备份失败: {}", msg.trim()));
    }
    let zip_path = PathBuf::from(&args[2]);
    // 只保留最近 MAX_BACKUPS 份（按修改时间倒序）
    if let Ok(rd) = std::fs::read_dir(&dir) {
        let mut files: Vec<(std::time::SystemTime, PathBuf)> = rd
            .filter_map(|e| e.ok())
            .filter(|e| {
                let n = e.file_name().to_string_lossy().to_string();
                n.starts_with("JiaoLongControl-config-") && n.ends_with(".zip")
            })
            .filter_map(|e| {
                let m = e.metadata().ok()?;
                let t = m.modified().ok()?;
                Some((t, e.path()))
            })
            .collect();
        files.sort_by(|a, b| b.0.cmp(&a.0));
        for (_, p) in files.into_iter().skip(MAX_BACKUPS) {
            let _ = std::fs::remove_file(p);
        }
    }
    let name = zip_path
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_default();
    Ok(json!({ "Path": zip_path.to_string_lossy(), "Name": name }))
}

pub fn list_backups() -> Vec<Value> {
    let dir = backup_dir();
    let mut out = Vec::new();
    let Ok(rd) = std::fs::read_dir(&dir) else {
        return out;
    };
    let mut files: Vec<(std::time::SystemTime, PathBuf, u64)> = rd
        .filter_map(|e| e.ok())
        .filter(|e| {
            let n = e.file_name().to_string_lossy().to_string();
            n.starts_with("JiaoLongControl-config-") && n.ends_with(".zip")
        })
        .filter_map(|e| {
            let m = e.metadata().ok()?;
            let t = m.modified().ok()?;
            Some((t, e.path(), m.len()))
        })
        .collect();
    files.sort_by(|a, b| b.0.cmp(&a.0));
    for (t, p, len) in files {
        let ms = t
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0);
        out.push(json!({
            "Name": p.file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_default(),
            "SizeBytes": len,
            "Time": win::format_local_datetime(ms),
        }));
    }
    out
}

/// 从备份恢复（只按白名单提取 config.yaml / adaptive-fan.json）。返回 (Name, Files)。
pub fn restore_backup(name: &str) -> Result<(String, i32), String> {
    let dir = backup_dir();
    if !dir.exists() {
        return Err("还没有任何备份".to_string());
    }
    let zip = if name.trim().is_empty() {
        list_backups()
            .first()
            .and_then(|v| v.get("Name"))
            .and_then(|v| v.as_str())
            .map(|s| dir.join(s))
            .ok_or_else(|| "没有可恢复的备份".to_string())?
    } else {
        let mut safe = sanitize_name(name);
        if !safe.to_ascii_lowercase().ends_with(".zip") {
            safe.push_str(".zip");
        }
        let p = dir.join(&safe);
        if !p.exists() {
            return Err("备份文件不存在".to_string());
        }
        p
    };
    let tmp = std::env::temp_dir().join(format!("jlc-restore-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).map_err(|e| format!("恢复失败: {e}"))?;
    let out = run_hidden(
        "tar.exe",
        &[
            "-xf",
            &zip.to_string_lossy(),
            "-C",
            &tmp.to_string_lossy(),
        ],
    )?;
    if !out.status.success() {
        let _ = std::fs::remove_dir_all(&tmp);
        return Err("恢复失败: 备份解压失败".to_string());
    }
    let cfg_dir = config_dir();
    std::fs::create_dir_all(&cfg_dir).map_err(|e| format!("恢复失败: {e}"))?;
    let mut restored = 0;
    for name in BACKUP_ENTRIES {
        let src = tmp.join(name);
        if src.is_file() {
            let dest = cfg_dir.join(name);
            let tmp_dest = cfg_dir.join(format!("{name}.restore.tmp"));
            std::fs::copy(&src, &tmp_dest).map_err(|e| format!("恢复失败: {e}"))?;
            std::fs::rename(&tmp_dest, &dest).map_err(|e| format!("恢复失败: {e}"))?;
            restored += 1;
        }
    }
    let _ = std::fs::remove_dir_all(&tmp);
    if restored == 0 {
        return Err("备份内没有可恢复的配置文件".to_string());
    }
    let file_name = zip
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_default();
    Ok((file_name, restored))
}

// ===== 键盘渐变灯（对齐 KeyboardGradientController） =====

const GRADIENT_STEPS: i32 = 60;
const GRADIENT_FRAME_MS: u64 = 100;
const GRADIENT_MAX_FAIL: i32 = 5;
const GRADIENT_MIN_VALUE: f32 = 0.35;

struct GradientSnap {
    restore_rgb: (u8, u8, u8),
    restore_brightness: Option<u8>,
    restore_mode: Option<u8>,
}

pub struct KeyboardGradient {
    running: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
    snap: Arc<Mutex<Option<GradientSnap>>>,
    thread: Mutex<Option<JoinHandle<()>>>,
}

impl Default for KeyboardGradient {
    fn default() -> Self {
        Self::new()
    }
}

impl KeyboardGradient {
    pub fn new() -> Self {
        Self {
            running: Arc::new(AtomicBool::new(false)),
            stop: Arc::new(AtomicBool::new(false)),
            snap: Arc::new(Mutex::new(None)),
            thread: Mutex::new(None),
        }
    }

    pub fn is_running(&self) -> bool {
        let handle_alive = self
            .thread
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .map(|h| !h.is_finished())
            .unwrap_or(false);
        self.running.load(Ordering::SeqCst) && handle_alive
    }

    pub fn start(&self) -> Result<(), String> {
        if self.is_running() {
            return Ok(());
        }
        // 1) 读当前颜色作为锚点（需要管理员/固件方法可用）
        let (ar, ag, ab) = firmware::get_rgb_color().map_err(|e| {
            format!("读取键盘颜色失败，无法启动渐变: {e}")
        })?;
        let restore_rgb = (ar, ag, ab);

        // 2) 快照亮度/模式；模式不是固定色则切换为固定色
        let restore_brightness = firmware::get_rgb_brightness().ok();
        let mode = firmware::get_rgb_mode().ok();
        let restore_mode = if mode != Some(2) {
            let m = mode.filter(|&v| v != 255);
            if let Err(e) = firmware::set_rgb_mode(2) {
                eprintln!("[gradient] 切换固定色模式失败: {e}");
            }
            m
        } else {
            None
        };
        *self.snap.lock().unwrap_or_else(|e| e.into_inner()) = Some(GradientSnap {
            restore_rgb,
            restore_brightness,
            restore_mode,
        });

        self.stop.store(false, Ordering::SeqCst);
        let running = self.running.clone();
        let stop = self.stop.clone();
        let spawn = std::thread::Builder::new()
            .name("jlc-kb-gradient".into())
            .spawn(move || gradient_loop(ar, ag, ab, running, stop));
        match spawn {
            Ok(h) => {
                *self.thread.lock().unwrap_or_else(|e| e.into_inner()) = Some(h);
                Ok(())
            }
            Err(e) => Err(format!("启动键盘渐变失败: {e}")),
        }
    }

    pub fn stop(&self) -> Result<(), String> {
        let snap_pending = self.snap.lock().unwrap_or_else(|e| e.into_inner()).is_some();
        if !self.running.load(Ordering::SeqCst) && !self.is_running() && !snap_pending {
            return Ok(());
        }
        self.stop.store(true, Ordering::SeqCst);
        let h = self.thread.lock().unwrap_or_else(|e| e.into_inner()).take();
        if let Some(h) = h {
            let _ = h.join();
        }
        self.running.store(false, Ordering::SeqCst);
        // 恢复快照
        let snap = self.snap.lock().unwrap_or_else(|e| e.into_inner()).take();
        if let Some(s) = snap {
            let (r, g, b) = s.restore_rgb;
            if let Err(e) = firmware::set_rgb_color(r, g, b) {
                eprintln!("[gradient] 恢复键盘颜色失败: {e}");
            }
            if let Some(br) = s.restore_brightness {
                let _ = firmware::set_rgb_brightness(br);
            }
            if let Some(m) = s.restore_mode {
                let _ = firmware::set_rgb_mode(m);
            }
        }
        Ok(())
    }
}

fn gradient_loop(anchor_r: u8, anchor_g: u8, anchor_b: u8, running: Arc<AtomicBool>, stop: Arc<AtomicBool>) {
    running.store(true, Ordering::SeqCst);
    let (hue0, _, v0) = rgb_to_hsv(anchor_r, anchor_g, anchor_b);
    let value = v0.max(GRADIENT_MIN_VALUE);
    let (mut lr, mut lg, mut lb) = (255u8, 255u8, 255u8);
    let mut fail = 0i32;
    while !stop.load(Ordering::SeqCst) {
        for j in 0..GRADIENT_STEPS {
            if stop.load(Ordering::SeqCst) {
                break;
            }
            let hue = (hue0 + 360.0 * j as f32 / GRADIENT_STEPS as f32) % 360.0;
            let (r, g, b) = hsv_to_rgb(hue, 1.0, value);
            if r != lr || g != lg || b != lb {
                match firmware::set_rgb_color(r, g, b) {
                    Ok(()) => {
                        lr = r;
                        lg = g;
                        lb = b;
                        fail = 0;
                    }
                    Err(e) => {
                        fail += 1;
                        eprintln!("[gradient] 写颜色失败 ({fail}/{GRADIENT_MAX_FAIL}): {e}");
                        if fail >= GRADIENT_MAX_FAIL {
                            running.store(false, Ordering::SeqCst);
                            return;
                        }
                    }
                }
            }
            // 100ms 可中断等待
            let deadline = std::time::Instant::now() + Duration::from_millis(GRADIENT_FRAME_MS);
            while std::time::Instant::now() < deadline {
                if stop.load(Ordering::SeqCst) {
                    break;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
        }
    }
    running.store(false, Ordering::SeqCst);
}

/// RGB → HSV（H 0..360, S 0..1, V 0..1），对齐 C# RgbToHsv。
fn rgb_to_hsv(r: u8, g: u8, b: u8) -> (f32, f32, f32) {
    let rf = r as f32 / 255.0;
    let gf = g as f32 / 255.0;
    let bf = b as f32 / 255.0;
    let max = rf.max(gf.max(bf));
    let min = rf.min(gf.min(bf));
    let delta = max - min;
    let mut hue = 0.0f32;
    if delta > 0.0 {
        if max == rf {
            hue = 60.0 * (((gf - bf) / delta) % 6.0);
        } else if max == gf {
            hue = 60.0 * ((bf - rf) / delta + 2.0);
        } else {
            hue = 60.0 * ((rf - gf) / delta + 4.0);
        }
    }
    if hue < 0.0 {
        hue += 360.0;
    }
    let sat = if max == 0.0 { 0.0 } else { delta / max };
    (hue, sat, max)
}

/// HSV → RGB，对齐 C# HsvToRgb。
fn hsv_to_rgb(hue: f32, sat: f32, val: f32) -> (u8, u8, u8) {
    let c = val * sat;
    let h6 = hue / 60.0;
    let x = c * (1.0 - ((h6 % 2.0) - 1.0).abs());
    let m = val - c;
    let (rf, gf, bf) = if hue < 60.0 {
        (c, x, 0.0)
    } else if hue < 120.0 {
        (x, c, 0.0)
    } else if hue < 180.0 {
        (0.0, c, x)
    } else if hue < 240.0 {
        (0.0, x, c)
    } else if hue < 300.0 {
        (x, 0.0, c)
    } else {
        (c, 0.0, x)
    };
    (
        ((rf + m) * 255.0).round() as u8,
        ((gf + m) * 255.0).round() as u8,
        ((bf + m) * 255.0).round() as u8,
    )
}

/// 物理核心按 CCD 分组（Zen4 移动 HX 为 2×等核数 CCD；无法确认时单组）。
pub fn core_topology() -> Value {
    let id = cpu::identity();
    let cores: Vec<i32> = (0..id.cores as i32).collect();
    let groups = if id.cores >= 8 && id.cores % 2 == 0 {
        let half = id.cores as i32 / 2;
        vec![
            json!({ "Index": 0, "Name": "CCD0", "Cores": (0..half).collect::<Vec<i32>>() }),
            json!({ "Index": 1, "Name": "CCD1", "Cores": (half..cores.len() as i32).collect::<Vec<i32>>() }),
        ]
    } else {
        vec![json!({ "Index": 0, "Name": "CCD0", "Cores": cores })]
    };
    json!({
        "Cores": id.cores,
        "Threads": id.threads,
        "Source": "rust-heuristic",
        "Groups": groups,
    })
}

// ===== 电池阈值状态（只读 EC 快照，对齐 C# BatteryController.GetStatus/BuildStatus） =====

fn y_get<'a>(v: &'a serde_yaml::Value, key: &str) -> Option<&'a serde_yaml::Value> {
    match v {
        serde_yaml::Value::Mapping(m) => m
            .iter()
            .find(|(k, _)| k.as_str() == Some(key))
            .map(|(_, val)| val),
        _ => None,
    }
}

/// 读取 EC 电池快照并组装成前端 `BatteryStatusType` 全字段。
/// EC 不可用时 `Available=false` 并带 `Error`，其余字段回退默认值。
pub fn battery_status(cfg: &config::Config) -> Value {
    let bat = y_get(&cfg.extra, "Battery");
    let allow_write = bat.and_then(|b| y_get(b, "AllowWrite")).and_then(|v| v.as_bool()).unwrap_or(false);
    let config_low = bat.and_then(|b| y_get(b, "Low")).and_then(|v| v.as_i64()).unwrap_or(60) as i32;
    let config_high = bat.and_then(|b| y_get(b, "High")).and_then(|v| v.as_i64()).unwrap_or(80) as i32;
    let allow_initial = bat
        .and_then(|b| y_get(b, "AllowInitialDischarge"))
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let guard_enabled = bat
        .and_then(|b| y_get(b, "GuardEnabled"))
        .and_then(|v| v.as_bool())
        .unwrap_or(false);

    let win = sys::power_status().battery_percent as i32;
    let ac_type = firmware::get_byte(firmware::METHOD_SYSTEM_AC_TYPE)
        .map(|v| v as i32)
        .unwrap_or(-1);

    let mut error = String::new();
    let mut available = false;
    let s = ec::global()
        .ok()
        .and_then(|e| -> Option<[u8; 22]> {
            let addrs: [u16; 22] = [
                0x847C, 0x8460, 0x83C0, 0x8370, 0x83A0, 0x83A1, 0x83A2, 0x8150, 0x8152, 0x8153,
                0x8154, 0x8394, 0x8395, 0x837C, 0x837D, 0x83C1, 0x8410, 0x8411, 0x8412, 0x8413,
                0x0000, 0x0000,
            ];
            let mut out = [0u8; 22];
            for (i, &addr) in addrs.iter().enumerate().take(20) {
                match e.kbc_read(addr) {
                    Ok(v) => out[i] = v,
                    Err(err) => {
                        if error.is_empty() {
                            error = format!("读取 EC 0x{addr:04X} 失败: {err}");
                        }
                        return None;
                    }
                }
            }
            Some(out)
        });
    if s.is_none() && error.is_empty() {
        error = ec::global().err().unwrap_or_else(|| "EC 驱动不可用".to_string());
    } else if s.is_some() {
        available = true;
    }

    let r = s.unwrap_or([0u8; 22]);
    let soc = r[0];
    let flags = r[1];
    let mode = r[2];
    let state = r[3];
    let substate = r[4];
    let native_high = r[5];
    let native_low = r[6];
    let mailbox_cmd = r[7];
    let mailbox_result = r[8];
    let mailbox_high = r[9];
    let mailbox_low = r[10];
    let r8394 = r[11];
    let r8395 = r[12];
    let r837c = r[13];
    let r837d = r[14];
    let r83c1 = r[15];
    let version = if available {
        format!("{:02X}.{:02X}.{:02X}.{:02X}", r[16], r[17], r[18], r[19])
    } else {
        String::new()
    };

    json!({
        "Available": available,
        "Poisoned": false,
        "PoisonReason": "",
        "Error": error,
        "Soc": if available { soc as i32 } else { 0 },
        "WindowsSoc": win,
        "AcOnline": available && (flags & 0x01) != 0,
        "BatteryPresent": available && (flags & 0x02) != 0,
        "Charging": available && (flags & 0x04) != 0,
        "Discharging": available && (flags & 0x08) != 0,
        "Mode": if available { mode as i32 } else { 0 },
        "State": if available { state as i32 } else { 0 },
        "NativeSubstate": if available { substate as i32 } else { 0 },
        "NativeHigh": if available { native_high as i32 } else { 0 },
        "NativeLow": if available { native_low as i32 } else { 0 },
        "MailboxCommand": if available { mailbox_cmd as i32 } else { 0 },
        "MailboxResult": if available { mailbox_result as i32 } else { 0 },
        "MailboxHigh": if available { mailbox_high as i32 } else { 0 },
        "MailboxLow": if available { mailbox_low as i32 } else { 0 },
        "FirmwareVersion": version,
        "ShutdownFlag": available && (r83c1 & 0x10) != 0,
        "RequestedCurrentZero": available && r837c == 0 && r837d == 0,
        "Raw8394": if available { r8394 as i32 } else { 0 },
        "Raw8395": if available { r8395 as i32 } else { 0 },
        "AllowWrite": allow_write,
        "ConfigLow": config_low,
        "ConfigHigh": config_high,
        "AllowInitialDischarge": allow_initial,
        "DriverReady": available,
        "GuardEnabled": guard_enabled,
        "GuardLastMessage": "",
        "GuardLastUtc": "",
        "AcType": ac_type,
        "Paused": available && mode == 0x02 && state == 0x31,
        "FullChargeOnceActive": false,
        "FullChargeOnceLow": 0,
        "FullChargeOnceHigh": 0,
        "ChargeFullOnceActive": false,
    })
}
