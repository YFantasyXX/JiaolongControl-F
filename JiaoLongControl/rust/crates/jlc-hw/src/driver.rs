//! 内核驱动服务管理（等价 C# `DriverLoader`）。
//!
//! 宝龙达 EC 读写依赖内核驱动 `JiaoLongDriver64.sys`：以 `SERVICE_KERNEL_DRIVER`
//! 类型注册为 SCM 服务并启动，程序退出时停止并删除（与 WPF 版行为一致）。
//! 这里直接用 advapi32 FFI，不引入 windows-sys 依赖。

use crate::win::to_wide;
use std::ffi::c_void;
use std::path::PathBuf;

pub type Handle = *mut c_void;

const SC_MANAGER_ALL_ACCESS: u32 = 0xF003F;
const SERVICE_ALL_ACCESS: u32 = 0xF01FF;
const SERVICE_KERNEL_DRIVER: u32 = 0x00000001;
const SERVICE_DEMAND_START: u32 = 0x00000003;
const SERVICE_ERROR_NORMAL: u32 = 0x00000001;
const SERVICE_CONTROL_STOP: u32 = 0x00000001;
const SERVICE_NO_CHANGE: u32 = 0xFFFF_FFFF;

#[repr(C)]
#[derive(Default, Clone, Copy)]
struct ServiceStatus {
    dwServiceType: u32,
    dwCurrentState: u32,
    dwControlsAccepted: u32,
    dwWin32ExitCode: u32,
    dwServiceSpecificExitCode: u32,
    dwCheckPoint: u32,
    dwWaitHint: u32,
}

#[link(name = "advapi32")]
extern "system" {
    fn OpenSCManagerW(lpMachineName: *const u16, lpDatabaseName: *const u16, dwDesiredAccess: u32) -> Handle;
    fn OpenServiceW(hSCManager: Handle, lpServiceName: *const u16, dwDesiredAccess: u32) -> Handle;
    fn CreateServiceW(
        hSCManager: Handle,
        lpServiceName: *const u16,
        lpDisplayName: *const u16,
        dwDesiredAccess: u32,
        dwServiceType: u32,
        dwStartType: u32,
        dwErrorControl: u32,
        lpBinaryPathName: *const u16,
        lpLoadOrderGroup: *const u16,
        lpdwTagId: *mut u32,
        lpDependencies: *const u16,
        lpServiceStartName: *const u16,
        lpPassword: *const u16,
    ) -> Handle;
    fn ChangeServiceConfigW(
        hService: Handle,
        dwServiceType: u32,
        dwStartType: u32,
        dwErrorControl: u32,
        lpBinaryPathName: *const u16,
        lpLoadOrderGroup: *const u16,
        lpdwTagId: *mut u32,
        lpDependencies: *const u16,
        lpServiceStartName: *const u16,
        lpPassword: *const u16,
        lpDisplayName: *const u16,
    ) -> i32;
    fn StartServiceW(hService: Handle, dwNumServiceArgs: u32, lpServiceArgVectors: *const *const u16) -> i32;
    fn ControlService(hService: Handle, dwControl: u32, lpServiceStatus: *mut ServiceStatus) -> i32;
    fn DeleteService(hService: Handle) -> i32;
    fn CloseServiceHandle(hService: Handle) -> i32;
}

/// 驱动服务名（与 WPF 版一致）。
pub const DRIVER_SERVICE: &str = "JiaoLongDriver64";

/// 驱动文件所在目录：程序目录/Drivers/Blding。
pub fn driver_dir() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.to_path_buf()))
        .unwrap_or_default()
        .join("Drivers")
        .join("Blding")
}

/// 驱动 .sys 完整路径。
pub fn sys_path() -> PathBuf {
    driver_dir().join("JiaoLongDriver64.sys")
}

/// 驱动用户态 DLL 完整路径。
pub fn dll_path() -> PathBuf {
    driver_dir().join("JiaoLongDriver64.dll")
}

/// 注册并启动内核驱动服务；已在运行则直接返回 Ok。
pub fn ensure_loaded() -> Result<(), String> {
    let path = sys_path();
    if !path.exists() {
        return Err(format!(
            "未找到驱动文件 {}（请确认已安装蛟龙控制驱动）",
            path.display()
        ));
    }
    let sys = to_wide(&path.to_string_lossy());
    let name = to_wide(DRIVER_SERVICE);

    let scm = unsafe { OpenSCManagerW(std::ptr::null(), std::ptr::null(), SC_MANAGER_ALL_ACCESS) };
    if scm.is_null() {
        return Err(format!(
            "OpenSCManager 失败 (error {})",
            unsafe { crate::win::GetLastError() }
        ));
    }
    let mut service = unsafe { OpenServiceW(scm, name.as_ptr(), SERVICE_ALL_ACCESS) };
    if service.is_null() {
        service = unsafe {
            CreateServiceW(
                scm,
                name.as_ptr(),
                name.as_ptr(),
                SERVICE_ALL_ACCESS,
                SERVICE_KERNEL_DRIVER,
                SERVICE_DEMAND_START,
                SERVICE_ERROR_NORMAL,
                sys.as_ptr(),
                std::ptr::null(),
                std::ptr::null_mut(),
                std::ptr::null(),
                std::ptr::null(),
                std::ptr::null(),
            )
        };
        if service.is_null() {
            let err = unsafe { crate::win::GetLastError() };
            unsafe { CloseServiceHandle(scm) };
            return Err(format!("创建驱动服务失败 (error {err})"));
        }
    } else {
        // 已存在：确保启动类型为「手动」，并解除可能的禁用状态
        unsafe {
            ChangeServiceConfigW(
                service,
                SERVICE_NO_CHANGE,
                SERVICE_DEMAND_START,
                SERVICE_NO_CHANGE,
                std::ptr::null(),
                std::ptr::null(),
                std::ptr::null_mut(),
                std::ptr::null(),
                std::ptr::null(),
                std::ptr::null(),
                std::ptr::null(),
            );
        }
    }

    let started = unsafe { StartServiceW(service, 0, std::ptr::null()) };
    let err = unsafe { crate::win::GetLastError() };
    unsafe {
        CloseServiceHandle(service);
        CloseServiceHandle(scm);
    }
    if started == 0 {
        // 1056 = 已在运行；1058 = 服务被禁用（上面已改为手动，可重试一次）
        if err == 1056 {
            return Ok(());
        }
        if err == 1058 {
            return Err(format!(
                "驱动服务 {DRIVER_SERVICE} 被系统禁用，请在「服务」管理器中将其启动类型改为“手动”并启动"
            ));
        }
        if err == 1275 {
            return Err("驱动签名验证失败，请检查 Windows「内核隔离 / 内存完整性」是否拦截了驱动".to_string());
        }
        return Err(format!("启动驱动服务失败 (error {err})"));
    }
    Ok(())
}

/// 停止并删除驱动服务（程序退出时调用，释放 .sys 文件锁）。
pub fn unload() {
    let name = to_wide(DRIVER_SERVICE);
    unsafe {
        let scm = OpenSCManagerW(std::ptr::null(), std::ptr::null(), SC_MANAGER_ALL_ACCESS);
        if scm.is_null() {
            return;
        }
        let service = OpenServiceW(scm, name.as_ptr(), SERVICE_ALL_ACCESS);
        if !service.is_null() {
            let mut status = ServiceStatus::default();
            ControlService(service, SERVICE_CONTROL_STOP, &mut status);
            DeleteService(service);
            CloseServiceHandle(service);
        }
        CloseServiceHandle(scm);
    }
}
