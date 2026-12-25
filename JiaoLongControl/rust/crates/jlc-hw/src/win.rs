//! 最小 Win32 FFI 封装（kernel32 / advapi32），不引入 windows-sys 依赖。
#![allow(non_snake_case)]

use std::ffi::{c_void, CString};
use std::sync::OnceLock;

pub type Handle = *mut c_void;
pub type Hmodule = *mut c_void;

pub const HKEY_LOCAL_MACHINE: isize = 0x80000002u32 as isize;

#[repr(C)]
pub struct MemoryStatusEx {
    pub dwLength: u32,
    pub dwMemoryLoad: u32,
    pub ullTotalPhys: u64,
    pub ullAvailPhys: u64,
    pub ullTotalPageFile: u64,
    pub ullAvailPageFile: u64,
    pub ullTotalVirtual: u64,
    pub ullAvailVirtual: u64,
    pub ullAvailExtendedVirtual: u64,
}

impl Default for MemoryStatusEx {
    fn default() -> Self {
        Self {
            dwLength: std::mem::size_of::<Self>() as u32,
            dwMemoryLoad: 0,
            ullTotalPhys: 0,
            ullAvailPhys: 0,
            ullTotalPageFile: 0,
            ullAvailPageFile: 0,
            ullTotalVirtual: 0,
            ullAvailVirtual: 0,
            ullAvailExtendedVirtual: 0,
        }
    }
}

#[repr(C)]
#[derive(Default, Clone, Copy)]
pub struct SystemPowerStatus {
    pub ACLineStatus: u8,
    pub BatteryFlag: u8,
    pub BatteryLifePercent: u8,
    pub SystemStatusFlag: u8,
    pub BatteryLifeTime: u32,
    pub BatteryFullLifeTime: u32,
}

#[repr(C)]
#[derive(Default, Clone, Copy)]
pub struct WinSystemTime {
    pub wYear: u16,
    pub wMonth: u16,
    pub wDayOfWeek: u16,
    pub wDay: u16,
    pub wHour: u16,
    pub wMinute: u16,
    pub wSecond: u16,
    pub wMilliseconds: u16,
}

#[link(name = "kernel32")]
extern "system" {
    pub fn LoadLibraryW(lpFileName: *const u16) -> Hmodule;
    pub fn GetProcAddress(hModule: Hmodule, lpProcName: *const u8) -> *mut c_void;
    pub fn FreeLibrary(hModule: Hmodule) -> i32;
    pub fn GetTickCount64() -> u64;
    pub fn GlobalMemoryStatusEx(lpBuffer: *mut MemoryStatusEx) -> i32;
    pub fn GetSystemPowerStatus(lpSystemPowerStatus: *mut SystemPowerStatus) -> i32;
    pub fn CreateMutexW(lpMutexAttributes: *mut c_void, bInitialOwner: i32, lpName: *const u16) -> Handle;
    pub fn WaitForSingleObject(hHandle: Handle, dwMilliseconds: u32) -> u32;
    pub fn ReleaseMutex(hMutex: Handle) -> i32;
    pub fn CloseHandle(hObject: Handle) -> i32;
    pub fn GetLastError() -> u32;
    pub fn GetCurrentProcess() -> Handle;
    pub fn GetSystemTimeAsFileTime(lpSystemTimeAsFileTime: *mut u64);
    pub fn FileTimeToLocalFileTime(lpFileTime: *const u64, lpLocalFileTime: *mut u64) -> i32;
    pub fn FileTimeToSystemTime(lpFileTime: *const u64, lpSystemTime: *mut WinSystemTime) -> i32;
    pub fn GetLogicalDriveStringsW(nBufferLength: u32, lpBuffer: *mut u16) -> u32;
    pub fn GetDriveTypeW(lpRootPathName: *const u16) -> u32;
    pub fn GetDiskFreeSpaceExW(
        lpDirectoryName: *const u16,
        lpFreeBytesAvailableToCaller: *mut u64,
        lpTotalNumberOfBytes: *mut u64,
        lpTotalNumberOfFreeBytes: *mut u64,
    ) -> i32;
    pub fn GetVolumeInformationW(
        lpRootPathName: *const u16,
        lpVolumeNameBuffer: *mut u16,
        nVolumeNameSize: u32,
        lpVolumeSerialNumber: *mut u32,
        lpMaximumComponentLength: *mut u32,
        lpFileSystemFlags: *mut u32,
        lpFileSystemNameBuffer: *mut u16,
        nFileSystemNameSize: u32,
    ) -> i32;
}

#[link(name = "advapi32")]
extern "system" {
    pub fn RegGetValueW(
        hkey: isize,
        lpSubKey: *const u16,
        lpValue: *const u16,
        dwFlags: u32,
        pdwType: *mut u32,
        pvData: *mut c_void,
        pcbData: *mut u32,
    ) -> i32;
    pub fn OpenProcessToken(processHandle: Handle, desiredAccess: u32, tokenHandle: *mut Handle) -> i32;
    pub fn GetTokenInformation(
        tokenHandle: Handle,
        tokenInformationClass: u32,
        tokenInformation: *mut c_void,
        tokenInformationLength: u32,
        returnLength: *mut u32,
    ) -> i32;
}

pub fn to_wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// 读取 HKLM 下 REG_SZ 值（REG_EXPAND_SZ 也尝试展开）。
pub fn reg_string(subkey: &str, value: &str) -> Option<String> {
    let sk = to_wide(subkey);
    let v = to_wide(value);
    let mut buf = vec![0u16; 1024];
    let mut size = (buf.len() * 2) as u32;
    // RRF_RT_REG_SZ | RRF_RT_REG_EXPAND_SZ
    let rc = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            sk.as_ptr(),
            v.as_ptr(),
            0x2 | 0x4,
            std::ptr::null_mut(),
            buf.as_mut_ptr() as *mut c_void,
            &mut size,
        )
    };
    if rc != 0 {
        return None;
    }
    let mut len = (size as usize) / 2;
    while len > 0 && buf[len - 1] == 0 {
        len -= 1;
    }
    Some(String::from_utf16_lossy(&buf[..len]).trim().to_string())
}

/// 读取 HKLM 下 REG_DWORD 值。
pub fn reg_dword(subkey: &str, value: &str) -> Option<u32> {
    let sk = to_wide(subkey);
    let v = to_wide(value);
    let mut data: u32 = 0;
    let mut size = 4u32;
    let rc = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            sk.as_ptr(),
            v.as_ptr(),
            0x10, // RRF_RT_REG_DWORD
            std::ptr::null_mut(),
            &mut data as *mut u32 as *mut c_void,
            &mut size,
        )
    };
    if rc == 0 {
        Some(data)
    } else {
        None
    }
}

pub struct DynamicLibrary {
    pub handle: Hmodule,
}

unsafe impl Send for DynamicLibrary {}
unsafe impl Sync for DynamicLibrary {}

impl DynamicLibrary {
    pub fn load(name: &str) -> Option<Self> {
        let w = to_wide(name);
        let h = unsafe { LoadLibraryW(w.as_ptr()) };
        if h.is_null() {
            None
        } else {
            Some(Self { handle: h })
        }
    }

    /// # Safety
    /// 调用方须保证函数指针签名与导出函数一致。
    pub unsafe fn symbol<T: Copy>(&self, name: &str) -> Option<T> {
        let c = CString::new(name).ok()?;
        let p = GetProcAddress(self.handle, c.as_ptr() as *const u8);
        if p.is_null() {
            None
        } else {
            Some(std::mem::transmute_copy::<*mut c_void, T>(&p))
        }
    }
}

impl Drop for DynamicLibrary {
    fn drop(&mut self) {
        if !self.handle.is_null() {
            unsafe {
                FreeLibrary(self.handle);
            }
        }
    }
}

/// 当前进程是否以管理员（提升）身份运行。
pub fn is_admin() -> bool {
    static ADMIN: OnceLock<bool> = OnceLock::new();
    *ADMIN.get_or_init(|| unsafe {
        let mut token: Handle = std::ptr::null_mut();
        if OpenProcessToken(GetCurrentProcess(), 0x0008 /* TOKEN_QUERY */, &mut token) == 0 {
            return false;
        }
        let mut elevation: u32 = 0;
        let mut ret: u32 = 0;
        let ok = GetTokenInformation(
            token,
            20, // TokenElevation
            &mut elevation as *mut u32 as *mut c_void,
            4,
            &mut ret,
        );
        CloseHandle(token);
        ok != 0 && elevation != 0
    })
}

/// 命名互斥量（例如与 C# ZenStates 共用的 `Global\Access_PCI`）。
pub struct NamedMutex(Handle);

impl NamedMutex {
    pub fn acquire(name: &str, timeout_ms: u32) -> Option<Self> {
        unsafe {
            let w = to_wide(name);
            let h = CreateMutexW(std::ptr::null_mut(), 0, w.as_ptr());
            if h.is_null() {
                return None;
            }
            let r = WaitForSingleObject(h, timeout_ms);
            // WAIT_OBJECT_0 = 0, WAIT_ABANDONED = 0x80
            if r == 0 || r == 0x80 {
                Some(Self(h))
            } else {
                CloseHandle(h);
                None
            }
        }
    }
}

impl Drop for NamedMutex {
    fn drop(&mut self) {
        unsafe {
            ReleaseMutex(self.0);
            CloseHandle(self.0);
        }
    }
}

/// Windows FILETIME（100ns since 1601-01-01）转 Unix 毫秒。
pub fn now_unix_ms() -> i64 {
    unsafe {
        let mut ft: u64 = 0;
        GetSystemTimeAsFileTime(&mut ft);
        // 1601-01-01 到 1970-01-01 的 100ns 数
        const EPOCH_DIFF_100NS: i64 = 116_444_736_000_000_000;
        ((ft as i64) - EPOCH_DIFF_100NS) / 10_000
    }
}

/// 把 Unix 毫秒格式化为本地时间 `yyyy-MM-dd HH:mm:ss`（对齐 C# `ToLocalTime().ToString("yyyy-MM-dd HH:mm:ss")`）。
pub fn format_local_datetime(unix_ms: i64) -> String {
    const EPOCH_DIFF_100NS: i64 = 116_444_736_000_000_000;
    let ft = (unix_ms * 10_000 + EPOCH_DIFF_100NS) as u64;
    let mut local: u64 = 0;
    let mut st = WinSystemTime::default();
    unsafe {
        if FileTimeToLocalFileTime(&ft, &mut local) == 0 {
            return String::new();
        }
        if FileTimeToSystemTime(&local, &mut st) == 0 {
            return String::new();
        }
    }
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
        st.wYear, st.wMonth, st.wDay, st.wHour, st.wMinute, st.wSecond
    )
}

/// 本地 HH:MM:SS（用系统时区偏移近似，直接读当地时间需要 GetLocalTime）。
pub fn local_hms() -> String {
    #[repr(C)]
    #[derive(Default, Clone, Copy)]
    struct SystemTime {
        wYear: u16,
        wMonth: u16,
        wDayOfWeek: u16,
        wDay: u16,
        wHour: u16,
        wMinute: u16,
        wSecond: u16,
        wMilliseconds: u16,
    }
    #[link(name = "kernel32")]
    extern "system" {
        fn GetLocalTime(lpSystemTime: *mut SystemTime);
    }
    let mut st = SystemTime::default();
    unsafe { GetLocalTime(&mut st) };
    format!("{:02}:{:02}:{:02}", st.wHour, st.wMinute, st.wSecond)
}

#[link(name = "shell32")]
extern "system" {
    /// 打开 URL/文件（对齐 C# Process.Start(UseShellExecute = true)）。
    pub fn ShellExecuteW(
        hwnd: Handle,
        lpOperation: *const u16,
        lpFile: *const u16,
        lpParameters: *const u16,
        lpDirectory: *const u16,
        nShowCmd: i32,
    ) -> Handle;
}
