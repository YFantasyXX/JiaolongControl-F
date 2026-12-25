//! 最小 WMI (COM) 客户端：直接 FFI 调 ole32/oleaut32，不引入额外 crate。
//!
//! 用途（对齐现版 C# 的 System.Management 查询）：
//! - root\WMI `MICommonInterface` → `MiInterface` 方法（CPU 功耗墙/温度墙、风扇转速、极速散热开关）
//! - root\WMI 电池类 `BatteryStaticData` / `BatteryFullChargedCapacity` / `BatteryCycleCount` / `BatteryStatus`
//! - root\cimv2 `Win32_PhysicalMemory` / `Win32_DiskDrive`
//!
//! 线程约束：`Wmi` 只能在创建它的线程上使用（内部在该线程 CoInitializeEx）。
//!
//! 注：虚表槽位按 Windows SDK 10.0.26100 的 wbemcli.h 核对：
//! - IWbemLocator: ConnectServer = 3
//! - IWbemServices: GetObject = 6, ExecQuery = 20, ExecMethod = 24（中间还有 PutClass/DeleteClass 等 8 个类操作，容易数漏）
//! - IEnumWbemClassObject: Reset = 3, Next = 4
//! - IWbemClassObject: Get = 4, Put = 5, SpawnInstance = 15, GetMethod = 19

#![allow(non_snake_case)]

use crate::win::to_wide;
use std::collections::HashMap;
use std::ffi::c_void;
use std::ptr;

#[repr(C)]
#[derive(Clone, Copy)]
struct Guid {
    data1: u32,
    data2: u16,
    data3: u16,
    data4: [u8; 8],
}

const CLSID_WBEM_LOCATOR: Guid = Guid {
    data1: 0x4590f811,
    data2: 0x1d3a,
    data3: 0x11d0,
    data4: [0x89, 0x1f, 0x00, 0xaa, 0x00, 0x4b, 0x2e, 0x24],
};
const IID_IWBEM_LOCATOR: Guid = Guid {
    data1: 0xdc12a687,
    data2: 0x737f,
    data3: 0x11cf,
    data4: [0x88, 0x4d, 0x00, 0xaa, 0x00, 0x4b, 0x2e, 0x24],
};

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct Variant {
    vt: u16,
    r1: u16,
    r2: u16,
    r3: u16,
    data: [u64; 2],
}

#[repr(C)]
struct SafeArrayBound {
    c_elements: u32,
    l_lbound: i32,
}

#[link(name = "ole32")]
extern "system" {
    fn CoInitializeEx(pv_reserved: *mut c_void, dw_co_init: u32) -> i32;
    fn CoUninitialize();
    fn CoCreateInstance(
        rclsid: *const Guid,
        punk_outer: *mut c_void,
        dw_cls_context: u32,
        riid: *const Guid,
        ppv: *mut *mut c_void,
    ) -> i32;
    fn CoSetProxyBlanket(
        p_proxy: *mut c_void,
        dw_authn_svc: u32,
        dw_authz_svc: u32,
        p_server_princ_name: *mut u16,
        dw_authn_level: u32,
        dw_imp_level: u32,
        p_auth_info: *mut c_void,
        dw_capabilities: u32,
    ) -> i32;
}

#[link(name = "oleaut32")]
extern "system" {
    fn SysAllocString(psz: *const u16) -> *mut u16;
    fn SysFreeString(bstr: *mut u16);
    fn SysStringLen(pbstr: *mut u16) -> u32;
    fn VariantClear(pvarg: *mut Variant) -> i32;
    fn SafeArrayCreate(vt: u16, c_dims: u32, rgsabound: *const SafeArrayBound) -> *mut c_void;
    fn SafeArrayAccessData(psa: *mut c_void, ppv_data: *mut *mut c_void) -> i32;
    fn SafeArrayUnaccessData(psa: *mut c_void) -> i32;
    fn SafeArrayDestroy(psa: *mut c_void) -> i32;
    fn SafeArrayGetLBound(psa: *mut c_void, n_dim: u32, pl_lbound: *mut i32) -> i32;
    fn SafeArrayGetUBound(psa: *mut c_void, n_dim: u32, pl_ubound: *mut i32) -> i32;
}

/// 从一个 COM 对象取 vtable 第 idx 项并转成具体的函数指针类型。
unsafe fn vfn<T: Copy>(obj: *mut c_void, idx: usize) -> T {
    let vt = *(obj as *const *const *const c_void);
    std::mem::transmute_copy::<*const c_void, T>(&*vt.add(idx))
}

unsafe fn com_release(obj: *mut c_void) {
    if !obj.is_null() {
        let f: unsafe extern "system" fn(*mut c_void) -> u32 = vfn(obj, 2);
        f(obj);
    }
}

struct ComPtr(*mut c_void);

impl Drop for ComPtr {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { com_release(self.0) };
        }
    }
}

unsafe fn alloc_bstr(s: &str) -> *mut u16 {
    let w = to_wide(s);
    SysAllocString(w.as_ptr())
}

unsafe fn bstr_to_string(p: *mut u16) -> String {
    if p.is_null() {
        return String::new();
    }
    let len = SysStringLen(p) as usize;
    let slice = std::slice::from_raw_parts(p as *const u16, len);
    String::from_utf16_lossy(slice)
}

unsafe fn safearray_bytes(psa: *mut c_void) -> Vec<u8> {
    if psa.is_null() {
        return Vec::new();
    }
    let mut lo = 0i32;
    let mut hi = -1i32;
    if SafeArrayGetLBound(psa, 1, &mut lo) < 0 || SafeArrayGetUBound(psa, 1, &mut hi) < 0 {
        return Vec::new();
    }
    if hi < lo {
        return Vec::new();
    }
    let len = (hi - lo + 1) as usize;
    let mut data: *mut c_void = ptr::null_mut();
    if SafeArrayAccessData(psa, &mut data) < 0 || data.is_null() {
        return Vec::new();
    }
    let out = std::slice::from_raw_parts(data as *const u8, len).to_vec();
    SafeArrayUnaccessData(psa);
    out
}

#[derive(Debug, Clone)]
pub enum WmiValue {
    Null,
    Int(i64),
    Float(f64),
    Bool(bool),
    Text(String),
    Bytes(Vec<u8>),
}

impl WmiValue {
    pub fn as_u64(&self) -> Option<u64> {
        match self {
            WmiValue::Int(v) => Some((*v).max(0) as u64),
            WmiValue::Float(v) => Some((*v).max(0.0) as u64),
            WmiValue::Text(s) => s.trim().parse::<u64>().ok(),
            WmiValue::Bool(b) => Some(*b as u64),
            _ => None,
        }
    }
    pub fn as_i64(&self) -> Option<i64> {
        match self {
            WmiValue::Int(v) => Some(*v),
            WmiValue::Float(v) => Some(*v as i64),
            WmiValue::Text(s) => s.trim().parse::<i64>().ok(),
            WmiValue::Bool(b) => Some(*b as i64),
            _ => None,
        }
    }
    pub fn as_bool(&self) -> Option<bool> {
        match self {
            WmiValue::Bool(b) => Some(*b),
            WmiValue::Int(v) => Some(*v != 0),
            WmiValue::Text(s) => match s.trim().to_ascii_lowercase().as_str() {
                "true" | "1" => Some(true),
                "false" | "0" => Some(false),
                _ => None,
            },
            _ => None,
        }
    }
    pub fn as_text(&self) -> String {
        match self {
            WmiValue::Text(s) => s.clone(),
            WmiValue::Int(v) => v.to_string(),
            WmiValue::Float(v) => v.to_string(),
            WmiValue::Bool(b) => b.to_string(),
            _ => String::new(),
        }
    }
    pub fn as_bytes(&self) -> Option<&[u8]> {
        match self {
            WmiValue::Bytes(v) => Some(v),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct WmiRow {
    map: HashMap<String, WmiValue>,
}

impl WmiRow {
    pub fn get(&self, name: &str) -> Option<&WmiValue> {
        self.map.get(name)
    }
    pub fn text(&self, name: &str) -> String {
        self.map
            .get(name)
            .map(|v| v.as_text())
            .unwrap_or_default()
            .trim()
            .to_string()
    }
    pub fn u64(&self, name: &str) -> Option<u64> {
        self.map.get(name).and_then(|v| v.as_u64())
    }
    pub fn i64(&self, name: &str) -> Option<i64> {
        self.map.get(name).and_then(|v| v.as_i64())
    }
    pub fn bool(&self, name: &str) -> Option<bool> {
        self.map.get(name).and_then(|v| v.as_bool())
    }
}

fn hr_text(hr: i32) -> String {
    if hr < 0 {
        format!("0x{:08X}", hr as u32)
    } else {
        format!("{hr}")
    }
}

pub struct Wmi {
    services: ComPtr,
    should_uninit: bool,
}

impl Wmi {
    pub fn connect(namespace: &str) -> Result<Wmi, String> {
        let hr = unsafe { CoInitializeEx(ptr::null_mut(), 0) }; // COINIT_MULTITHREADED
        // S_OK(0)/S_FALSE(1) 需要配对 CoUninitialize; RPC_E_CHANGED_MODE(0x80010106) 表示线程已有 COM，仍可继续
        let should_uninit = hr == 0 || hr == 1;
        if hr < 0 && (hr as u32) != 0x8001_0106 {
            return Err(format!("CoInitializeEx 失败 hr={}", hr_text(hr)));
        }

        let mut locator: *mut c_void = ptr::null_mut();
        let hr = unsafe {
            CoCreateInstance(
                &CLSID_WBEM_LOCATOR,
                ptr::null_mut(),
                0x1 | 0x4, // CLSCTX_INPROC_SERVER | CLSCTX_LOCAL_SERVER
                &IID_IWBEM_LOCATOR,
                &mut locator,
            )
        };
        if hr < 0 || locator.is_null() {
            if should_uninit {
                unsafe { CoUninitialize() };
            }
            return Err(format!("创建 WbemLocator 失败 hr={}", hr_text(hr)));
        }
        let locator = ComPtr(locator);

        let ns = unsafe { alloc_bstr(namespace) };
        let mut svc: *mut c_void = ptr::null_mut();
        let connect: unsafe extern "system" fn(
            *mut c_void,
            *mut u16,
            *mut u16,
            *mut u16,
            *mut u16,
            i32,
            *mut u16,
            *mut c_void,
            *mut *mut c_void,
        ) -> i32 = unsafe { vfn(locator.0, 3) };
        let hr = unsafe {
            connect(
                locator.0,
                ns,
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null_mut(),
                0,
                ptr::null_mut(),
                ptr::null_mut(),
                &mut svc,
            )
        };
        unsafe { SysFreeString(ns) };
        if hr < 0 || svc.is_null() {
            if should_uninit {
                unsafe { CoUninitialize() };
            }
            return Err(format!(
                "连接 WMI 命名空间 {namespace} 失败 hr={}",
                hr_text(hr)
            ));
        }
        // 显式设置代理身份验证级别（Windows 10+ 本地 WMI 部分场景默认级别会返回 WBEM_E_ACCESS_DENIED）
        unsafe {
            CoSetProxyBlanket(
                svc,
                10, // RPC_C_AUTHN_WINNT
                0,  // RPC_C_AUTHZ_NONE
                ptr::null_mut(),
                3, // RPC_C_AUTHN_LEVEL_CALL
                3, // RPC_C_IMP_LEVEL_IMPERSONATE
                ptr::null_mut(),
                0, // EOAC_NONE
            );
        }
        Ok(Wmi {
            services: ComPtr(svc),
            should_uninit,
        })
    }

    /// 执行 WQL 查询，返回原始对象列表。
    fn raw_query(&self, wql: &str) -> Result<Vec<ComPtr>, String> {
        let lang = unsafe { alloc_bstr("WQL") };
        let q = unsafe { alloc_bstr(wql) };
        let exec_query: unsafe extern "system" fn(
            *mut c_void,
            *mut u16,
            *mut u16,
            i32,
            *mut c_void,
            *mut *mut c_void,
        ) -> i32 = unsafe { vfn(self.services.0, 20) };
        let mut en: *mut c_void = ptr::null_mut();
        // WBEM_FLAG_RETURN_IMMEDIATELY(0x10) | WBEM_FLAG_FORWARD_ONLY(0x20)
        let hr = unsafe {
            exec_query(
                self.services.0,
                lang,
                q,
                0,
                ptr::null_mut(),
                &mut en,
            )
        };
        if hr < 0 || en.is_null() {
            unsafe {
                SysFreeString(lang);
                SysFreeString(q);
            }
            return Err(format!("WMI 查询失败 hr={} ({wql})", hr_text(hr)));
        }
        let en = ComPtr(en);
        let next: unsafe extern "system" fn(
            *mut c_void,
            i32,
            u32,
            *mut *mut c_void,
            *mut u32,
        ) -> i32 = unsafe { vfn(en.0, 4) };
        let mut out = Vec::new();
        loop {
            let mut obj: *mut c_void = ptr::null_mut();
            let mut got: u32 = 0;
            let hr = unsafe { next(en.0, -1 /* WBEM_INFINITE */, 1, &mut obj, &mut got) };
            if hr < 0 {
                unsafe {
                    SysFreeString(lang);
                    SysFreeString(q);
                }
                return Err(format!("WMI 枚举失败 hr={}", hr_text(hr)));
            }
            if got == 0 || obj.is_null() {
                break;
            }
            out.push(ComPtr(obj));
        }
        unsafe {
            SysFreeString(lang);
            SysFreeString(q);
        }
        Ok(out)
    }

    /// 查询并把指定列解码成行（wql 里要 SELECT 这些列）。
    pub fn query(&self, wql: &str, columns: &[&str]) -> Result<Vec<WmiRow>, String> {
        let objs = self.raw_query(wql)?;
        let mut rows = Vec::with_capacity(objs.len());
        for o in &objs {
            rows.push(unsafe { extract_row(o.0, columns) });
        }
        Ok(rows)
    }

    fn get_object(&self, object_path: &str) -> Result<ComPtr, String> {
        let path = unsafe { alloc_bstr(object_path) };
        let f: unsafe extern "system" fn(
            *mut c_void,
            *mut u16,
            i32,
            *mut c_void,
            *mut *mut c_void,
            *mut *mut c_void,
        ) -> i32 = unsafe { vfn(self.services.0, 6) };
        let mut obj: *mut c_void = ptr::null_mut();
        let mut call_result: *mut c_void = ptr::null_mut();
        let hr = unsafe {
            f(
                self.services.0,
                path,
                0,
                ptr::null_mut(),
                &mut obj,
                &mut call_result,
            )
        };
        unsafe {
            SysFreeString(path);
            if !call_result.is_null() {
                com_release(call_result);
            }
        }
        if hr < 0 || obj.is_null() {
            return Err(format!(
                "WMI GetObject({object_path}) 失败 hr={}",
                hr_text(hr)
            ));
        }
        Ok(ComPtr(obj))
    }

    /// 调用 `MICommonInterface.MiInterface` 方法（root\WMI）：入参/出参都是 32 字节数组 `InData`/`OutData`。
    ///
    /// 走 `IWbemServices::ExecMethod`（SDK 头文件有声明、虚表位确定），不依赖 IWbemClassObject::Invoke。
    pub fn call_mi(&self, in_data: &[u8; 32]) -> Result<Vec<u8>, String> {
        // 1) 找到实例的 InstanceName，拼对象路径
        let rows = self.query(
            "SELECT InstanceName FROM MICommonInterface",
            &["InstanceName"],
        )?;
        let inst_name = rows
            .first()
            .map(|r| r.text("InstanceName"))
            .filter(|s| !s.is_empty())
            .ok_or_else(|| "未找到 MICommonInterface 实例（本机不支持固件 EC 方法）".to_string())?;
        let obj_path = format!(
            "MICommonInterface.InstanceName=\"{}\"",
            inst_name.replace('\\', "\\\\").replace('"', "\\\"")
        );

        // 2) 取类的方法签名，生成入参实例
        let in_params = unsafe { self.build_in_params(&obj_path, in_data)? };

        // 3) ExecMethod
        let path_b = unsafe { alloc_bstr(&obj_path) };
        let method_b = unsafe { alloc_bstr("MiInterface") };
        let exec_method: unsafe extern "system" fn(
            *mut c_void,
            *mut u16,
            *mut u16,
            i32,
            *mut c_void,
            *mut c_void,
            *mut *mut c_void,
            *mut c_void,
        ) -> i32 = unsafe { vfn(self.services.0, 24) };
        let mut out_params: *mut c_void = ptr::null_mut();
        let hr = unsafe {
            exec_method(
                self.services.0,
                path_b,
                method_b,
                0,
                ptr::null_mut(),
                in_params.0,
                &mut out_params,
                ptr::null_mut(),
            )
        };
        unsafe {
            SysFreeString(path_b);
            SysFreeString(method_b);
        }
        if hr < 0 || out_params.is_null() {
            return Err(format!("调用 MiInterface 失败 hr={}", hr_text(hr)));
        }
        let out_params = ComPtr(out_params);
        let row = unsafe { extract_row(out_params.0, &["OutData"]) };
        Ok(row
            .get("OutData")
            .and_then(|v| v.as_bytes())
            .map(|b| b.to_vec())
            .unwrap_or_default())
    }

    /// 构造 MiInterface 的入参对象（InData = SAFEARRAY(UI1)，CIM 类型 CIM_FLAG_ARRAY|CIM_UINT8）。
    unsafe fn build_in_params(
        &self,
        obj_path: &str,
        in_data: &[u8; 32],
    ) -> Result<ComPtr, String> {
        // 类对象取方法签名
        let class_obj = self
            .get_object("MICommonInterface")
            .or_else(|_| self.get_object(obj_path))?;
        let get_method: unsafe extern "system" fn(
            *mut c_void,
            *const u16,
            i32,
            *mut *mut c_void,
            *mut *mut c_void,
        ) -> i32 = vfn(class_obj.0, 19);
        let method_w = to_wide("MiInterface");
        let mut in_sig: *mut c_void = ptr::null_mut();
        let mut out_sig: *mut c_void = ptr::null_mut();
        let hr = get_method(
            class_obj.0,
            method_w.as_ptr(),
            0,
            &mut in_sig,
            &mut out_sig,
        );
        if !out_sig.is_null() {
            com_release(out_sig);
        }
        if hr < 0 || in_sig.is_null() {
            return Err(format!("取 MiInterface 方法签名失败 hr={}", hr_text(hr)));
        }
        let in_sig = ComPtr(in_sig);

        // SpawnInstance(0) 生成入参实例
        let spawn: unsafe extern "system" fn(*mut c_void, i32, *mut *mut c_void) -> i32 =
            vfn(in_sig.0, 15);
        let mut in_obj: *mut c_void = ptr::null_mut();
        let hr = spawn(in_sig.0, 0, &mut in_obj);
        if hr < 0 || in_obj.is_null() {
            return Err(format!("创建入参实例失败 hr={}", hr_text(hr)));
        }
        let in_obj = ComPtr(in_obj);

        // InData = SAFEARRAY(UI1)
        let sab = SafeArrayBound {
            c_elements: in_data.len() as u32,
            l_lbound: 0,
        };
        let psa = SafeArrayCreate(0x11 /* VT_UI1 */, 1, &sab);
        if psa.is_null() {
            return Err("创建 InData 安全数组失败".to_string());
        }
        let put: unsafe extern "system" fn(
            *mut c_void,
            *const u16,
            i32,
            *mut Variant,
            u32,
        ) -> i32 = vfn(in_obj.0, 5);
        let mut buf: *mut c_void = ptr::null_mut();
        if SafeArrayAccessData(psa, &mut buf) < 0 || buf.is_null() {
            let _ = SafeArrayDestroy(psa);
            return Err("锁定 InData 安全数组失败".to_string());
        }
        std::ptr::copy_nonoverlapping(in_data.as_ptr(), buf as *mut u8, in_data.len());
        SafeArrayUnaccessData(psa);

        let mut var = Variant::default();
        var.vt = 0x2011; // VT_ARRAY | VT_UI1
        var.data[0] = psa as u64;
        let name_w = to_wide("InData");
        // CIM_FLAG_ARRAY(0x2000) | CIM_UINT8(17) = 0x2011
        let hr = put(in_obj.0, name_w.as_ptr(), 0, &mut var, 0x2011);
        VariantClear(&mut var); // 释放本地 SAFEARRAY（Put 内部已拷贝）
        if hr < 0 {
            return Err(format!("写入 InData 失败 hr={}", hr_text(hr)));
        }
        Ok(in_obj)
    }
}

impl Drop for Wmi {
    fn drop(&mut self) {
        // 先释放 services 再 CoUninitialize
        unsafe {
            com_release(self.services.0);
        }
        self.services.0 = ptr::null_mut();
        if self.should_uninit {
            unsafe { CoUninitialize() };
        }
    }
}

unsafe fn decode_variant(var: &Variant) -> WmiValue {
    match var.vt {
        0 | 1 => WmiValue::Null, // VT_EMPTY / VT_NULL
        2 => WmiValue::Int((var.data[0] as u16 as i16) as i64), // VT_I2
        3 => WmiValue::Int((var.data[0] as u32 as i32) as i64), // VT_I4
        4 => WmiValue::Float(f32::from_bits(var.data[0] as u32) as f64), // VT_R4
        5 => WmiValue::Float(f64::from_bits(var.data[0])),      // VT_R8
        8 => WmiValue::Text(bstr_to_string(var.data[0] as *mut u16)), // VT_BSTR
        11 => WmiValue::Bool(var.data[0] as u16 as i16 != 0),   // VT_BOOL
        16 => WmiValue::Int((var.data[0] as u8 as i8) as i64),  // VT_I1
        17 => WmiValue::Int(var.data[0] as u8 as i64),          // VT_UI1
        18 => WmiValue::Int(var.data[0] as u16 as i64),         // VT_UI2
        19 => WmiValue::Int(var.data[0] as u32 as i64),         // VT_UI4
        20 => WmiValue::Int(var.data[0] as i64),                // VT_I8
        21 => WmiValue::Int(var.data[0] as i64),                // VT_UI8
        0x2011 => WmiValue::Bytes(safearray_bytes(var.data[0] as *mut c_void)), // VT_ARRAY|VT_UI1
        _ => WmiValue::Null,
    }
}

/// IWbemClassObject::Get = 虚表槽位 4。
unsafe fn extract_row(obj: *mut c_void, columns: &[&str]) -> WmiRow {
    let get: unsafe extern "system" fn(
        *mut c_void,
        *const u16,
        i32,
        *mut Variant,
        *mut u32,
        *mut i32,
    ) -> i32 = vfn(obj, 4);
    let mut map = HashMap::new();
    for col in columns {
        let name_w = to_wide(col);
        let mut var = Variant::default();
        let mut cim_type: u32 = 0;
        let mut flavor: i32 = 0;
        let hr = get(
            obj,
            name_w.as_ptr(),
            0,
            &mut var,
            &mut cim_type,
            &mut flavor,
        );
        let val = if hr >= 0 {
            let v = decode_variant(&var);
            VariantClear(&mut var);
            v
        } else {
            WmiValue::Null
        };
        map.insert((*col).to_string(), val);
    }
    WmiRow { map }
}

// ===== 线程内 WMI 会话复用（避免每次查询都 CoInitializeEx / ConnectServer / CoSetProxyBlanket） =====

use std::cell::RefCell;
use std::rc::Rc;

thread_local! {
    static WMI_SESSIONS: RefCell<HashMap<&'static str, Rc<Wmi>>> = RefCell::new(HashMap::new());
}

/// 订阅 WMI 事件（IWbemServices::ExecNotificationQuery 虚表槽 22），阻塞循环直到失败/断开。
/// 回调在调用线程执行；`on_started` 在订阅成功后调用一次。
pub fn watch_events(
    namespace: &str,
    wql: &str,
    columns: &[&str],
    mut on_started: impl FnMut(),
    mut on_row: impl FnMut(WmiRow),
) -> Result<(), String> {
    let w = Wmi::connect(namespace)?;
    let lang = unsafe { alloc_bstr("WQL") };
    let q = unsafe { alloc_bstr(wql) };
    let exec: unsafe extern "system" fn(
        *mut c_void,
        *mut u16,
        *mut u16,
        i32,
        *mut c_void,
        *mut *mut c_void,
    ) -> i32 = unsafe { vfn(w.services.0, 22) };
    let mut en: *mut c_void = ptr::null_mut();
    // WBEM_FLAG_RETURN_IMMEDIATELY(0x10) | WBEM_FLAG_FORWARD_ONLY(0x20)
    let hr = unsafe { exec(w.services.0, lang, q, 0x30, ptr::null_mut(), &mut en) };
    unsafe {
        SysFreeString(lang);
        SysFreeString(q);
    }
    if hr < 0 || en.is_null() {
        return Err(format!("WMI 事件订阅失败 hr={} ({wql})", hr_text(hr)));
    }
    let en = ComPtr(en);
    on_started();
    let next: unsafe extern "system" fn(
        *mut c_void,
        i32,
        u32,
        *mut *mut c_void,
        *mut u32,
    ) -> i32 = unsafe { vfn(en.0, 4) };
    loop {
        let mut obj: *mut c_void = ptr::null_mut();
        let mut got: u32 = 0;
        // WBEM_INFINITE = -1
        let hr = unsafe { next(en.0, -1, 1, &mut obj, &mut got) };
        if hr < 0 {
            return Err(format!("WMI 事件等待失败 hr={}", hr_text(hr)));
        }
        if got == 0 || obj.is_null() {
            break;
        }
        let row = unsafe { extract_row(obj, columns) };
        unsafe { com_release(obj) };
        on_row(row);
    }
    Ok(())
}

/// 在当前线程复用指定命名空间的 Wmi 会话（COM 对象线程亲和；每线程一份）。
/// 连接失败不缓存，下次调用重试；线程退出时 Rc 归零触发 Drop（Release + CoUninitialize）。
pub fn with_session<R>(namespace: &'static str, f: impl FnOnce(&Wmi) -> Result<R, String>) -> Result<R, String> {
    let session = WMI_SESSIONS.with(|cell| -> Result<Rc<Wmi>, String> {
        let mut map = cell.borrow_mut();
        if let Some(w) = map.get(namespace) {
            return Ok(w.clone());
        }
        let w = Rc::new(Wmi::connect(namespace)?);
        map.insert(namespace, w.clone());
        Ok(w)
    })?;
    f(&session)
}
