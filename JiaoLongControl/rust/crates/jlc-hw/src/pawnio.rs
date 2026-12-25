//! PawnIO 客户端（动态加载 PawnIOLib.dll，加载 RyzenSMU.bin 模块）。
//!
//! 与现版 PawnIO.cs 的加载顺序一致：应用目录 -> 注册表 Uninstall\PawnIO 的 InstallLocation
//! -> %ProgramFiles%\PawnIO -> 系统搜索路径。只加载，不负责安装内核驱动。

use crate::win::{self, DynamicLibrary};
use std::ffi::c_void;
use std::path::PathBuf;

type FnOpen = unsafe extern "system" fn(*mut *mut c_void) -> i32;
type FnLoad = unsafe extern "system" fn(*mut c_void, *const u8, usize) -> i32;
type FnExecute = unsafe extern "system" fn(
    *mut c_void,
    *const i8,
    *const u64,
    usize,
    *mut u64,
    usize,
    *mut usize,
) -> i32;
type FnClose = unsafe extern "system" fn(*mut c_void) -> i32;

pub struct PawnIo {
    _lib: DynamicLibrary,
    handle: *mut c_void,
    execute: FnExecute,
    close: FnClose,
}

unsafe impl Send for PawnIo {}

impl PawnIo {
    /// 打开 PawnIO 并加载模块 blob（RyzenSMU.bin 的完整字节）。
    pub fn open(module_blob: &[u8]) -> Result<Self, String> {
        let lib = load_lib().ok_or_else(|| {
            "未找到 PawnIOLib.dll（需要管理员权限，并已从 https://pawnio.eu/ 安装 PawnIO）".to_string()
        })?;
        let open: FnOpen = unsafe { lib.symbol("pawnio_open") }
            .ok_or_else(|| "PawnIOLib.dll 缺少 pawnio_open".to_string())?;
        let load: FnLoad = unsafe { lib.symbol("pawnio_load") }
            .ok_or_else(|| "PawnIOLib.dll 缺少 pawnio_load".to_string())?;
        let execute: FnExecute = unsafe { lib.symbol("pawnio_execute") }
            .ok_or_else(|| "PawnIOLib.dll 缺少 pawnio_execute".to_string())?;
        let close: FnClose = unsafe { lib.symbol("pawnio_close") }
            .ok_or_else(|| "PawnIOLib.dll 缺少 pawnio_close".to_string())?;

        let mut handle: *mut c_void = std::ptr::null_mut();
        let rc = unsafe { open(&mut handle) };
        if rc != 0 || handle.is_null() {
            return Err(format!(
                "pawnio_open 失败 (0x{:X})，请确认 PawnIO 驱动服务已安装且正在运行",
                rc
            ));
        }
        let rc = unsafe { load(handle, module_blob.as_ptr(), module_blob.len()) };
        if rc != 0 {
            unsafe { close(handle) };
            return Err(format!("pawnio_load 加载 RyzenSMU 模块失败 (0x{rc:X})"));
        }
        Ok(Self {
            _lib: lib,
            handle,
            execute,
            close,
        })
    }

    pub fn execute(&self, name: &str, inputs: &[u64], out_count: usize) -> Result<Vec<u64>, String> {
        let c = std::ffi::CString::new(name).map_err(|_| "函数名包含 NUL".to_string())?;
        let mut outputs = vec![0u64; out_count];
        let mut ret_size: usize = 0;
        let rc = unsafe {
            (self.execute)(
                self.handle,
                c.as_ptr(),
                if inputs.is_empty() {
                    std::ptr::null()
                } else {
                    inputs.as_ptr()
                },
                inputs.len(),
                outputs.as_mut_ptr(),
                out_count,
                &mut ret_size,
            )
        };
        if rc != 0 {
            return Err(format!("PawnIO 执行 {name} 失败 (0x{rc:X})"));
        }
        Ok(outputs)
    }
}

impl Drop for PawnIo {
    fn drop(&mut self) {
        unsafe {
            (self.close)(self.handle);
        }
    }
}

fn load_lib() -> Option<DynamicLibrary> {
    let mut candidates: Vec<String> = Vec::new();
    if let Ok(p) = std::env::var("JLC_PAWNIO_DLL") {
        candidates.push(p);
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            candidates.push(
                dir.join("Drivers")
                    .join("PawnIO")
                    .join("PawnIOLib.dll")
                    .to_string_lossy()
                    .to_string(),
            );
        }
    }
    // 注册表 InstallLocation
    if let Some(loc) = win::reg_string(
        r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\PawnIO",
        "InstallLocation",
    ) {
        let loc = loc.trim().trim_matches('"');
        if !loc.is_empty() {
            candidates.push(format!(r"{}\PawnIOLib.dll", loc));
        }
    }
    let pf = std::env::var("ProgramFiles").unwrap_or_else(|_| r"C:\Program Files".to_string());
    candidates.push(format!(r"{}\PawnIO\PawnIOLib.dll", pf));
    candidates.push("PawnIOLib.dll".to_string());

    for c in candidates {
        if c == "PawnIOLib.dll" {
            if let Some(lib) = DynamicLibrary::load(&c) {
                return Some(lib);
            }
        } else if std::path::Path::new(&c).exists() {
            if let Some(lib) = DynamicLibrary::load(&c) {
                return Some(lib);
            }
        }
    }
    None
}

/// 定位 PawnIO 模块脚本（RyzenSMU.bin）。
pub fn locate_module(name: &str) -> Option<PathBuf> {
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Ok(dir) = std::env::var("JLC_PAWNIO_DIR") {
        candidates.push(PathBuf::from(dir).join(name));
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            candidates.push(dir.join("Drivers").join("PawnIO").join(name));
        }
    }
    candidates.push(
        PathBuf::from(r"C:\Program Files\JiaoLongControl\Drivers\PawnIO").join(name),
    );
    candidates.push(PathBuf::from("Drivers/PawnIO").join(name));
    candidates.push(PathBuf::from("../../Drivers/PawnIO").join(name));
    candidates.push(PathBuf::from("../../../Drivers/PawnIO").join(name));
    candidates.into_iter().find(|p| p.exists())
}
