//! 宝龙达 EC 端口访问：Blding64 驱动端口 IO + KBC 0x62/0x66 事务（只读部分）+ TSR 温度。
//!
//! 与现版 EcKbcChannel / Blding64 的端口时序、地址白名单一致：
//! - KBC 读: 0x66=0x92, 数据口 0x62 先发地址高字节再发低字节, 再读回 1 字节。
//! - TSR6..TSR9: 0x841C..0x841F，读取前先经 0x4E/0x4F 选择 EC 寄存器（Blding64 的 EC 通道）。
//! - 不做写操作：Part 1 只读；控制写入在 Part 2 的 control.rs 里按同一白名单再做。

use crate::win::DynamicLibrary;
use std::sync::{Mutex, OnceLock};

const PORT_STATUS: u16 = 0x66;
const PORT_DATA: u16 = 0x62;
const CMD_READ: u8 = 0x92;
const IO_TIMEOUT_MS: u64 = 600;

const EC_ADDR_PORT: u16 = 0x4E;
const EC_DATA_PORT: u16 = 0x4F;

pub const TSR6: u16 = 0x841C;
pub const TSR7: u16 = 0x841D;
pub const TSR8: u16 = 0x841E;
pub const TSR9: u16 = 0x841F;
/// 低段 TSR 起始地址（0x8418..0x841B，推断为 TSR2..TSR5；0x8417=TSR1 本机为 0）
pub const TSR_AUX_BASE: u16 = 0x8418;

/// EC RAM 风扇寄存器（对齐现版 ECMemoryTable）
const FAN1_RPM_SET: u16 = 0xC83C;
const FAN2_RPM_SET: u16 = 0xC83D;
const FAN_MASK_REG: u16 = 0xB20;

type FnInit = unsafe extern "system" fn() -> i32;
type FnShutdown = unsafe extern "system" fn();
type FnGet = unsafe extern "system" fn(u16, *mut u8, u8) -> i32;
type FnSet = unsafe extern "system" fn(u16, u8, u8) -> i32;
/// Bldring64/WinIO 风格物理内存映射请求结构（40 字节）：
/// `{ size (in), phys_addr (in), section_handle (out), mapped_base (out), section_object (out) }`。
/// `MapPhysToLin` 传入结构体指针并返回 `mapped_base`；`UnmapPhysicalMemory` 传入同一个结构体指针。
type FnMapPhys = unsafe extern "system" fn(*mut [u64; 5]) -> *mut u8;
type FnUnmapPhys = unsafe extern "system" fn(*mut [u64; 5]) -> i32;

/// 已映射的 EC 物理内存窗口（仅读）。
struct EcMem {
    ptr: *const u8,
    window: crate::acpi::EcMemWindow,
    req: Box<[u64; 5]>,
    unmap: FnUnmapPhys,
}

unsafe impl Send for EcMem {}
unsafe impl Sync for EcMem {}

impl EcMem {
    #[inline]
    fn read(&self, ec_addr: u16) -> Option<u8> {
        let off = self.window.offset_of(ec_addr)?;
        // volatile：EC RAM 由硬件并发更新，禁止编译器缓存/合并读取
        Some(unsafe { std::ptr::read_volatile(self.ptr.add(off)) })
    }
}

// 驱动 DLL 的导出函数并不遵守 Win64 ABI 的易失/非易失寄存器约定（实测会破坏 rbx/rsi/rdi 等），
// release 优化后把状态放在寄存器里就会被踩坏（报错乱码/访问违规）。这里用汇编包装保存/恢复
// 全部非易失 GPR、XMM6-15 与标志位，再按 Win64 约定（16 字节栈对齐 + 32 字节 shadow space）调用。
extern "system" {
    fn jlc_safe_call3(func: usize, a1: usize, a2: usize, a3: usize) -> i64;
}

core::arch::global_asm!(
    r#"
.text
.globl jlc_safe_call3
.def jlc_safe_call3; .scl 2; .type 32; .endef
jlc_safe_call3:
    push rbp
    mov rbp, rsp
    push rbx
    push rsi
    push rdi
    push r12
    push r13
    push r14
    push r15
    pushfq
    sub rsp, 0xA0
    movdqu [rsp + 0x00], xmm6
    movdqu [rsp + 0x10], xmm7
    movdqu [rsp + 0x20], xmm8
    movdqu [rsp + 0x30], xmm9
    movdqu [rsp + 0x40], xmm10
    movdqu [rsp + 0x50], xmm11
    movdqu [rsp + 0x60], xmm12
    movdqu [rsp + 0x70], xmm13
    movdqu [rsp + 0x80], xmm14
    movdqu [rsp + 0x90], xmm15
    sub rsp, 0x20
    mov r10, rcx
    mov rcx, rdx
    mov rdx, r8
    mov r8, r9
    call r10
    add rsp, 0x20
    movdqu xmm6, [rsp + 0x00]
    movdqu xmm7, [rsp + 0x10]
    movdqu xmm8, [rsp + 0x20]
    movdqu xmm9, [rsp + 0x30]
    movdqu xmm10, [rsp + 0x40]
    movdqu xmm11, [rsp + 0x50]
    movdqu xmm12, [rsp + 0x60]
    movdqu xmm13, [rsp + 0x70]
    movdqu xmm14, [rsp + 0x80]
    movdqu xmm15, [rsp + 0x90]
    add rsp, 0xA0
    popfq
    pop r15
    pop r14
    pop r13
    pop r12
    pop rdi
    pop rsi
    pop rbx
    pop rbp
    ret
"#
);

static IO_LOCK: Mutex<()> = Mutex::new(());

pub struct Ec {
    _lib: DynamicLibrary,
    _shutdown: FnShutdown,
    get: FnGet,
    set: FnSet,
    /// ACPI 声明的 EC RAM 物理内存窗口（映射成功时启用，仅用于读加速）
    mem: Option<EcMem>,
}

impl Drop for Ec {
    fn drop(&mut self) {
        if let Some(m) = self.mem.take() {
            unsafe {
                jlc_safe_call3(m.unmap as usize, m.req.as_ptr() as usize, 0, 0);
            }
        }
    }
}

fn map_ec_memory(lib: &DynamicLibrary) -> Option<EcMem> {
    let window = crate::acpi::discover()?;
    let map: FnMapPhys = unsafe { lib.symbol("MapPhysToLin")? };
    let unmap: FnUnmapPhys = unsafe { lib.symbol("UnmapPhysicalMemory")? };
    let mut req: Box<[u64; 5]> = Box::new([window.len as u64, window.phys_base, 0, 0, 0]);
    let ptr = unsafe { jlc_safe_call3(map as usize, req.as_mut_ptr() as usize, 0, 0) } as *mut u8;
    if ptr.is_null() {
        return None;
    }
    Some(EcMem {
        ptr,
        window,
        req,
        unmap,
    })
}

unsafe impl Send for Ec {}
unsafe impl Sync for Ec {}

/// 查找 Blding 驱动 DLL：环境变量 -> 程序安装目录 -> 当前目录。
fn locate_blding_dll() -> Option<String> {
    if let Ok(p) = std::env::var("JLC_BLDING_DLL") {
        if std::path::Path::new(&p).exists() {
            return Some(p);
        }
    }
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.to_path_buf()))
        .unwrap_or_default();
    let mut candidates: Vec<std::path::PathBuf> = Vec::new();
    candidates.push(exe_dir.join("Drivers").join("Blding").join("JiaoLongDriver64.dll"));
    candidates.push(
        std::path::PathBuf::from(r"C:\Program Files\JiaoLongControl\Drivers\Blding\JiaoLongDriver64.dll"),
    );
    candidates.push(std::path::PathBuf::from("Drivers/Blding/JiaoLongDriver64.dll"));
    candidates.push(std::path::PathBuf::from("../../Drivers/Blding/JiaoLongDriver64.dll"));
    for p in candidates {
        if p.exists() {
            return Some(p.to_string_lossy().to_string());
        }
    }
    None
}

impl Ec {
    pub fn open() -> Result<Self, String> {
        // 内核驱动服务必须先在跑，InitializeBldring 才能成功（与 WPF 版 DriverLoader 顺序一致）
        crate::driver::ensure_loaded()?;
        let path = locate_blding_dll()
            .ok_or_else(|| "未找到 JiaoLongDriver64.dll（请确认已安装蛟龙控制驱动）".to_string())?;
        let lib = DynamicLibrary::load(&path)
            .ok_or_else(|| format!("加载 JiaoLongDriver64.dll 失败: {path}"))?;
        let init: FnInit = unsafe {
            lib.symbol("InitializeBldring")
                .ok_or_else(|| "缺少导出 InitializeBldring".to_string())?
        };
        let shutdown: FnShutdown = unsafe {
            lib.symbol("ShutdownBldring")
                .ok_or_else(|| "缺少导出 ShutdownBldring".to_string())?
        };
        let get: FnGet = unsafe {
            lib.symbol("GetBLDPortVal")
                .ok_or_else(|| "缺少导出 GetBLDPortVal".to_string())?
        };
        let set: FnSet = unsafe {
            lib.symbol("SetBLDPortVal")
                .ok_or_else(|| "缺少导出 SetBLDPortVal".to_string())?
        };
        let ok = unsafe { jlc_safe_call3(init as usize, 0, 0, 0) };
        if (ok & 0xFF) == 0 {
            return Err("Blding 驱动初始化失败（需要管理员权限且驱动服务 JiaoLongDriver64 正在运行）".to_string());
        }
        let mem = map_ec_memory(&lib);
        let ec = Self {
            _lib: lib,
            _shutdown: shutdown,
            get,
            set,
            mem,
        };
        ec.ec_init();
        Ok(ec)
    }

    /// 当前是否已启用 ACPI EC 内存窗口直读。
    pub fn memory_window(&self) -> Option<(u64, u32, u16)> {
        self.mem.as_ref().map(|m| (m.window.phys_base, m.window.len, m.window.ec_base))
    }

    fn port_read(&self, port: u16) -> Result<u8, String> {
        // 驱动内部按 DWORD 写回（历史上是 DWORD* 参数），只给 1 字节会踩坏相邻栈变量；
        // 这里给 8 字节缓冲兜底，只取首字节。
        let mut buf = [0u8; 8];
        let ok = unsafe {
            jlc_safe_call3(self.get as usize, port as usize, buf.as_mut_ptr() as usize, 1)
        };
        if (ok & 0xFF) == 0 {
            Err(format!("读取 EC 端口 0x{port:02X} 失败"))
        } else {
            Ok(buf[0])
        }
    }

    fn port_write(&self, port: u16, value: u8) -> Result<(), String> {
        let ok = unsafe {
            jlc_safe_call3(self.set as usize, port as usize, value as usize, 1)
        };
        if (ok & 0xFF) == 0 {
            Err(format!("写入 EC 端口 0x{port:02X} 失败"))
        } else {
            Ok(())
        }
    }

    fn ec_select(&self, addr: u16) -> Result<(), String> {
        let hi = (addr >> 8) as u8;
        let lo = (addr & 0xFF) as u8;
        self.port_write(EC_ADDR_PORT, 0x2E)?;
        self.port_write(EC_DATA_PORT, 0x11)?;
        self.port_write(EC_ADDR_PORT, 0x2F)?;
        self.port_write(EC_DATA_PORT, hi)?;
        self.port_write(EC_ADDR_PORT, 0x2E)?;
        self.port_write(EC_DATA_PORT, 0x10)?;
        self.port_write(EC_ADDR_PORT, 0x2F)?;
        self.port_write(EC_DATA_PORT, lo)?;
        Ok(())
    }

    /// Blding64 的 EC 通道读（0x4E/0x4F），与 KBC 0x62/0x66 通道共用一把锁。
    fn ec_ram_read(&self, addr: u16) -> Result<u8, String> {
        let _g = IO_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        self.ec_select(addr)?;
        self.port_write(EC_ADDR_PORT, 0x2E)?;
        self.port_write(EC_DATA_PORT, 0x12)?;
        self.port_write(EC_ADDR_PORT, 0x2F)?;
        self.port_read(EC_DATA_PORT)
    }

    fn ec_ram_write(&self, addr: u16, data: u8) -> Result<(), String> {
        let _g = IO_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        self.ec_select(addr)?;
        self.port_write(EC_ADDR_PORT, 0x2E)?;
        self.port_write(EC_DATA_PORT, 0x12)?;
        self.port_write(EC_ADDR_PORT, 0x2F)?;
        self.port_write(EC_DATA_PORT, data)
    }

    fn ec_init(&self) {
        // 与 Blding64.EC_init 一致: 0x2000 == 0x55 时置位 0x1060 bit7
        if let Ok(id) = self.ec_ram_read(0x2000) {
            if id == 0x55 {
                if let Ok(v) = self.ec_ram_read(0x1060) {
                    let _ = self.ec_ram_write(0x1060, v | 0x80);
                }
            }
        }
    }

    fn wait_for(&self, mask: u8, expected: u8) -> Result<(), String> {
        let start = unsafe { crate::win::GetTickCount64() };
        loop {
            let status = self.port_read(PORT_STATUS)?;
            if status == 0xFF {
                return Err("EC 状态为 0xFF（控制器/通道不可用）".to_string());
            }
            if (status & mask) == expected {
                return Ok(());
            }
            if unsafe { crate::win::GetTickCount64() } - start >= IO_TIMEOUT_MS {
                return Err("EC 端口等待超时，事务状态不确定".to_string());
            }
            // KBC 端口不可密集轮询（实测自旋读会干扰事务并导致读取失败/驱动异常），保持 1ms 节奏
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
    }

    /// 单字节读取（只读白名单校验）。地址落在 ACPI EC 内存窗口内时直接内存直读（不走 KBC 端口），
    /// 否则走 KBC 0x92 事务。
    pub fn kbc_read(&self, addr: u16) -> Result<u8, String> {
        if !is_allowed_read(addr) {
            return Err(format!("读取地址 0x{addr:04X} 不在白名单内"));
        }
        if let Some(m) = &self.mem {
            if let Some(v) = m.read(addr) {
                return Ok(v);
            }
        }
        let _g = IO_LOCK.lock().unwrap_or_else(|e| e.into_inner());

        let mut status = self.port_read(PORT_STATUS)?;
        if status == 0xFF {
            return Err("EC 状态为 0xFF（控制器/通道不可用）".to_string());
        }
        // 已存在未取走的输出字节（OBF=1，例如上一事务/其它进程残留）：先读空再继续
        if (status & 0x01) != 0 {
            let _ = self.port_read(PORT_DATA);
            status = self.port_read(PORT_STATUS)?;
            if status == 0xFF {
                return Err("EC 状态为 0xFF（控制器/通道不可用）".to_string());
            }
        }
        if (status & 0x23) != 0 {
            return Err(format!("EC 忙或 SCI 待处理 (0x{status:02X})，未提交命令"));
        }
        self.port_write(PORT_STATUS, CMD_READ)?;
        for b in [((addr >> 8) & 0xFF) as u8, (addr & 0xFF) as u8] {
            self.wait_for(0x02, 0x00)?;
            self.port_write(PORT_DATA, b)?;
            self.wait_for(0x02, 0x00)?;
        }
        self.wait_for(0x01, 0x01)?;
        self.port_read(PORT_DATA)
    }

    /// TSR6..TSR9（0x841C..0x841F）；读不到返回 -1。缓存 1.2s（快照刷新与 AutoFan 1s 拍共享，避免重复 4 次 KBC 事务）。
    pub fn tsr_temps(&self) -> (i32, i32, i32, i32) {
        use std::sync::{Mutex, OnceLock};
        use std::time::{Duration, Instant};
        static CACHE: OnceLock<Mutex<Option<(Instant, (i32, i32, i32, i32))>>> = OnceLock::new();
        let lock = CACHE.get_or_init(|| Mutex::new(None));
        {
            let g = lock.lock().unwrap_or_else(|e| e.into_inner());
            if let Some((at, v)) = *g {
                if at.elapsed() < Duration::from_millis(1200) {
                    return v;
                }
            }
        }
        let read = |addr: u16| -> i32 {
            self.kbc_read(addr)
                .map(|v| v as i32)
                .unwrap_or(-1)
        };
        let v = (read(TSR6), read(TSR7), read(TSR8), read(TSR9));
        let mut g = lock.lock().unwrap_or_else(|e| e.into_inner());
        *g = Some((Instant::now(), v));
        v
    }

    /// 只读扫描 0x8410..=0x841F 整块（固件版本 0x8410..13 → 未文档化 0x8414..1B → TSR6..9 0x841C..1F）。
    /// 纯只读（白名单内 0x92 KBC 读），不写任何寄存器；用于「EC 只读扫描」诊断与发现未文档化温度通道。
    /// 返回每个地址的 (addr, 读数)；单地址失败为 None（不中断整块扫描）。
    pub fn scan_temps_block(&self) -> Vec<(u16, Option<u8>)> {
        (0x8410u16..=0x841F)
            .map(|a| (a, self.kbc_read(a).ok()))
            .collect()
    }

    /// 宽范围只读扫描：0x8000..=0x85FF（EC 主 RAM 区）+ 0xC800..=0xC8FF（风扇控制区）。
    /// 返回仅非零项 (addr, 值)，单地址失败跳过；用于发现风扇 PWM / 目标转速等未文档化寄存器。
    /// 连续失败达到阈值（例如 EC 通道异常/整段不可读）时提前结束，避免长时间阻塞；全程只读。
    pub fn scan_wide(&self) -> Vec<(u16, u8)> {
        const MAX_CONSECUTIVE_FAILS: u32 = 6;
        let mut out = Vec::new();
        let mut fails: u32 = 0;
        for addr in (0x8000u16..=0x85FF).chain(0xC800u16..=0xC8FF) {
            match self.kbc_read(addr) {
                Ok(v) => {
                    fails = 0;
                    if v != 0 {
                        out.push((addr, v));
                    }
                }
                Err(e) => {
                    // 端口超时 / 控制器不可用（0xFF）属致命错误：继续扫只会连续超时，直接中止
                    if e.contains("超时") || e.contains("0xFF") {
                        break;
                    }
                    fails += 1;
                    if fails >= MAX_CONSECUTIVE_FAILS {
                        break;
                    }
                }
            }
        }
        out
    }

    /// 风扇实测转速（EC RAM 0x849B..0x849E：F1HI/F1LO、F2HI/F2LO，高字节在前）。
    /// 由 ACPI EC SSDT 的 `CFNH` 方法确认：F1=CPU 风扇、F2=GPU 风扇。
    /// 返回 `(cpu_rpm, gpu_rpm)`；读取失败或数值明显越界（> 10000 RPM）时返回 None。
    pub fn fan_rpms(&self) -> Option<(i32, i32)> {
        let hi1 = self.kbc_read(0x849B).ok()? as i32;
        let lo1 = self.kbc_read(0x849C).ok()? as i32;
        let hi2 = self.kbc_read(0x849D).ok()? as i32;
        let lo2 = self.kbc_read(0x849E).ok()? as i32;
        let cpu = fan_rpm_from_bytes(hi1 as u8, lo1 as u8);
        let gpu = fan_rpm_from_bytes(hi2 as u8, lo2 as u8);
        if cpu > 10_000 || gpu > 10_000 {
            return None;
        }
        Some((cpu, gpu))
    }

    /// EC 功耗/温度保护寄存器（只读）：
    /// - CSPL (0x84F6)：持续功耗上限（W，PL1 口径；DSDT `MSPL` 按平台钳位 45/55W 后 ×1000 以 mW 上报）
    /// - FPPT (0x84F7)：短时功耗上限（W，PL2 口径；DSDT `MFPT` 钳位 65/75W 后 ×1000 以 mW 上报）
    /// - CTCL (0x84F8)：临界温度上限（℃；DSDT `COMM` 原值上报，实测 95）
    /// 返回 (CSPL, FPPT, CTCL)；任一读取失败返回 None。
    pub fn power_limits(&self) -> Option<(u8, u8, u8)> {
        let cspl = self.kbc_read(0x84F6).ok()?;
        let fppt = self.kbc_read(0x84F7).ok()?;
        let ctcl = self.kbc_read(0x84F8).ok()?;
        Some((cspl, fppt, ctcl))
    }

    /// 低段 TSR 0x8418..0x841B（布局上位于 TSR6..9 之前，按 0x8417=TSR1 推断为 TSR2..TSR5）。
    /// v86 扫描实测本机 0x8417=0、0x8418..0x841B=45/32/31/31 四路有效温度；读不到为 -1，缓存 1.2s。
    pub fn tsr_aux_temps(&self) -> (i32, i32, i32, i32) {
        use std::sync::{Mutex, OnceLock};
        use std::time::{Duration, Instant};
        static CACHE: OnceLock<Mutex<Option<(Instant, (i32, i32, i32, i32))>>> = OnceLock::new();
        let lock = CACHE.get_or_init(|| Mutex::new(None));
        {
            let g = lock.lock().unwrap_or_else(|e| e.into_inner());
            if let Some((at, v)) = *g {
                if at.elapsed() < Duration::from_millis(1200) {
                    return v;
                }
            }
        }
        let read = |addr: u16| -> i32 { self.kbc_read(addr).map(|v| v as i32).unwrap_or(-1) };
        let v = (
            read(TSR_AUX_BASE),
            read(TSR_AUX_BASE + 1),
            read(TSR_AUX_BASE + 2),
            read(TSR_AUX_BASE + 3),
        );
        let mut g = lock.lock().unwrap_or_else(|e| e.into_inner());
        *g = Some((Instant::now(), v));
        v
    }

    /// 绕过快照缓存直接读 TSR6（测试/预热用）
    pub fn tsr6_raw(&self) -> i32 {
        self.kbc_read(TSR6).map(|v| v as i32).unwrap_or(-1)
    }

    /// EC RAM 写入（仅风扇控制寄存器白名单）。与 Blding64.EC_RAM_WRITE 时序一致。
    fn ec_ram_write_checked(&self, addr: u16, data: u8) -> Result<(), String> {
        if !matches!(addr, 0x1060 | FAN1_RPM_SET | FAN2_RPM_SET | FAN_MASK_REG) {
            return Err(format!("EC RAM 写入地址 0x{addr:04X} 不在白名单内，已拒绝"));
        }
        self.ec_ram_write(addr, data)
    }

    /// CPU 风扇固定转速字节：写 0xC83C + 置位 0xB20 bit1（对齐 Blding64.CpuFanSetSpeed）。
    pub fn set_cpu_fan_byte(&self, speed: u8) -> Result<(), String> {
        self.ec_ram_write_checked(FAN1_RPM_SET, speed)?;
        let mask = self.ec_ram_read(FAN_MASK_REG)? | 0x02;
        self.ec_ram_write_checked(FAN_MASK_REG, mask)
    }

    /// GPU 风扇固定转速字节：写 0xC83D + 置位 0xB20 bit3（对齐 Blding64.GpuFanSetSpeed）。
    pub fn set_gpu_fan_byte(&self, speed: u8) -> Result<(), String> {
        self.ec_ram_write_checked(FAN2_RPM_SET, speed)?;
        let mask = self.ec_ram_read(FAN_MASK_REG)? | 0x08;
        self.ec_ram_write_checked(FAN_MASK_REG, mask)
    }

    /// 交还 EC 控制（对齐 Blding64.RemoveFanSpeed：GPU→CPU→清空 0xB20）。
    pub fn reset_fan_speed(&self) -> Result<(), String> {
        self.set_gpu_fan_byte(0)?;
        self.set_cpu_fan_byte(0)?;
        self.ec_ram_write_checked(FAN_MASK_REG, 0)
    }

    /// 充电阈值摘要（对齐 BatteryController.GetChargeSummaryCached：0x83C0/0x8370/0x83A1/0x83A2）。
    /// 返回 (enabled, low, high, paused)；读取失败时沿用默认值。
    pub fn charge_summary(&self) -> (bool, i32, i32, bool) {
        let mode = match self.kbc_read(0x83C0) {
            Ok(v) => v,
            Err(_) => return (false, 0, 0, false),
        };
        if mode != 0x48 {
            let paused = mode == 0x02 && matches!(self.kbc_read(0x8370), Ok(0x31));
            return (false, 0, 0, paused);
        }
        match (self.kbc_read(0x83A1), self.kbc_read(0x83A2)) {
            (Ok(h), Ok(l)) if l >= 1 && h <= 100 && l < h => (true, l as i32, h as i32, false),
            _ => (false, 0, 0, false),
        }
    }

    /// Part 2: 供 control.rs 使用；白名单外写拒绝。
    pub fn kbc_write(&self, addr: u16, value: u8) -> Result<(), String> {
        if !is_allowed_write(addr, value) {
            return Err(format!("写入 (0x{addr:04X}=0x{value:02X}) 不在白名单内，已拒绝"));
        }
        let _g = IO_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut status = self.port_read(PORT_STATUS)?;
        if status == 0xFF {
            return Err("EC 状态为 0xFF（控制器/通道不可用）".to_string());
        }
        // 已存在未取走的输出字节（OBF=1，例如上一事务/其它进程残留）：先读空再继续
        if (status & 0x01) != 0 {
            let _ = self.port_read(PORT_DATA);
            status = self.port_read(PORT_STATUS)?;
            if status == 0xFF {
                return Err("EC 状态为 0xFF（控制器/通道不可用）".to_string());
            }
        }
        if (status & 0x23) != 0 {
            return Err(format!("EC 忙或 SCI 待处理 (0x{status:02X})，未提交命令"));
        }
        self.port_write(PORT_STATUS, 0x93)?;
        for b in [((addr >> 8) & 0xFF) as u8, (addr & 0xFF) as u8, value] {
            self.wait_for(0x02, 0x00)?;
            self.port_write(PORT_DATA, b)?;
            self.wait_for(0x02, 0x00)?;
        }
        Ok(())
    }
}

/// F1HI/F2HI 在高字节（大端）：`RPM = hi * 256 + lo`。
#[inline]
fn fan_rpm_from_bytes(hi: u8, lo: u8) -> i32 {
    ((hi as i32) << 8) | lo as i32
}

fn is_allowed_read(addr: u16) -> bool {
    matches!(
        addr,
        0x8150..=0x8154
            | 0x83C0
            | 0x8370
            | 0x8394
            | 0x8395
            | 0x83A0..=0x83A2
            | 0x837C
            | 0x837D
            | 0x8460
            | 0x847C
            | 0x83C1
            | 0x8410..=0x841F
            // 宽范围只读白名单（仅 kbc_read 放行；写白名单 is_allowed_write 不受影响）
            | 0x8000..=0x85FF
            | 0xC800..=0xC8FF
    )
}

fn is_allowed_write(addr: u16, value: u8) -> bool {
    match addr {
        0x8150 => value == 0x10,
        0x8151 => matches!(value, 0x0D | 0x0E | 0x0F),
        0x8153 | 0x8154 => (1..=100).contains(&value),
        _ => false,
    }
}

static EC: OnceLock<Result<Ec, String>> = OnceLock::new();

pub fn global() -> Result<&'static Ec, String> {
    match EC.get_or_init(Ec::open) {
        Ok(e) => Ok(e),
        Err(err) => Err(err.clone()),
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn fan_rpm_uses_big_endian_bytes() {
        assert_eq!(super::fan_rpm_from_bytes(0x04, 0x8C), 1164);
        assert_eq!(super::fan_rpm_from_bytes(0x04, 0xD5), 1237);
        assert_eq!(super::fan_rpm_from_bytes(0x00, 0x00), 0);
    }

    #[test]
    #[ignore = "访问真实 EC 硬件，仅在实机手动运行"]
    fn ec_kbc_probe() {
        let e = super::global().expect("ec open");
        let mut ok = 0;
        let mut last = Ok(0u8);
        for _ in 0..6 {
            last = e.kbc_read(super::TSR6);
            if last.is_ok() {
                ok += 1;
            }
            std::thread::sleep(std::time::Duration::from_millis(60));
        }
        eprintln!("kbc_read ok={ok}/6 last={last:?}");
        assert!(ok >= 1, "kbc_read failed: {last:?}");
    }

    #[test]
    #[ignore = "访问真实 EC 物理内存窗口，仅在实机手动运行"]
    fn probe_ec_memory_window() {
        let w = crate::acpi::discover().expect("ACPI DSDT 应声明 EC 内存窗口");
        eprintln!("window: {w:?}");
        assert_eq!(w.ec_base & 0xFF00, 0x8400, "EC 窗口页应为 0x84xx");
        assert_eq!(w.offset_of(0x841C), Some(0x1C));
        // 结构见 Bldring64/WinIO: { size, phys_addr, out: section_handle, out: mapped_base, out: section_object }
        type FnMap = unsafe extern "system" fn(*mut [u64; 5]) -> *mut u8;
        type FnUnmap = unsafe extern "system" fn(*mut [u64; 5]) -> i32;
        let path = std::env::var("JLC_BLDING_DLL").expect("JLC_BLDING_DLL");
        let lib = crate::win::DynamicLibrary::load(&path).expect("load dll");
        let (init, map, unmap) = unsafe {
            (
                lib.symbol::<super::FnInit>("InitializeBldring").expect("init sym"),
                lib.symbol::<FnMap>("MapPhysToLin").expect("map sym"),
                lib.symbol::<FnUnmap>("UnmapPhysicalMemory").expect("unmap sym"),
            )
        };
        let ok = unsafe { super::jlc_safe_call3(init as usize, 0, 0, 0) };
        eprintln!("init -> {ok:#x}");
        let mut st = [w.len as u64, w.phys_base, 0, 0, 0];
        let ptr = unsafe { super::jlc_safe_call3(map as usize, st.as_mut_ptr() as usize, 0, 0) } as *mut u8;
        eprintln!(
            "MapPhysToLin -> {ptr:?} st={:x?} last_err={}",
            st,
            unsafe { crate::win::GetLastError() }
        );
        if !ptr.is_null() {
            for a in [0x8410u16, 0x8417, 0x8418, 0x841C, 0x841D, 0x841F, 0x8420, 0x8425, 0x844C, 0x8450, 0x8454, 0x8456, 0x8460, 0x8461, 0x848E, 0x848F, 0x8496, 0x849B, 0x849C, 0x849D, 0x849E, 0x84A8, 0x84D0, 0x84D1, 0x84D2, 0x84E1, 0x84E3, 0x84E4, 0x84E8, 0x84E9, 0x84EA, 0x84EB, 0x84F0, 0x84F2, 0x84F3, 0x84F4, 0x84F6, 0x84F7, 0x84F8] {
                let off = (a - w.ec_base) as usize;
                if off < w.len as usize {
                    let memv = unsafe { std::ptr::read_volatile(ptr.add(off)) };
                    eprintln!("addr 0x{a:04X}: mem={memv} (0x{memv:02X})");
                }
            }
            let un = unsafe { super::jlc_safe_call3(unmap as usize, st.as_mut_ptr() as usize, 0, 0) };
            eprintln!("Unmap -> {un:#x}");
        }
    }
}
