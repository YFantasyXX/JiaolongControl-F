//! 系统级信息：内存占用、电源状态、运行时间。

use crate::win;

#[derive(Debug, Clone, Default)]
pub struct MemoryInfo {
    pub total_bytes: u64,
    pub available_bytes: u64,
    pub used_bytes: u64,
    pub load_percent: u32,
    pub page_total_bytes: u64,
    pub page_used_bytes: u64,
    pub page_percent: u32,
}

pub fn memory() -> MemoryInfo {
    let mut ms = win::MemoryStatusEx::default();
    let ok = unsafe { win::GlobalMemoryStatusEx(&mut ms) } != 0;
    if !ok {
        return MemoryInfo::default();
    }
    MemoryInfo {
        total_bytes: ms.ullTotalPhys,
        available_bytes: ms.ullAvailPhys,
        used_bytes: ms.ullTotalPhys.saturating_sub(ms.ullAvailPhys),
        load_percent: ms.dwMemoryLoad,
        page_total_bytes: ms.ullTotalPageFile,
        page_used_bytes: ms.ullTotalPageFile.saturating_sub(ms.ullAvailPageFile),
        page_percent: if ms.ullTotalPageFile > 0 {
            ((100.0 * (ms.ullTotalPageFile.saturating_sub(ms.ullAvailPageFile)) as f64)
                / ms.ullTotalPageFile as f64)
                .round() as u32
        } else {
            0
        },
    }
}

#[derive(Debug, Clone, Default)]
pub struct PowerStatus {
    pub known: bool,
    pub on_ac: bool,
    pub has_battery: bool,
    pub battery_percent: u8,
}

pub fn power_status() -> PowerStatus {
    let mut st = win::SystemPowerStatus::default();
    let ok = unsafe { win::GetSystemPowerStatus(&mut st) } != 0;
    if !ok {
        return PowerStatus::default();
    }
    // ACLineStatus: 0 电池 / 1 交流 / 255 未知
    // BatteryFlag: 128=无电池, 255=未知
    PowerStatus {
        known: true,
        on_ac: st.ACLineStatus == 1,
        has_battery: st.BatteryFlag != 128 && st.BatteryFlag != 255,
        battery_percent: if st.BatteryLifePercent == 255 {
            0
        } else {
            st.BatteryLifePercent
        },
    }
}

/// 与现版 FormatUptime 一致: >=1 天显示 "X天 HH:MM", 否则 "HH:MM"。
pub fn uptime_text() -> String {
    let ms = unsafe { win::GetTickCount64() };
    let total_minutes = ms / 60_000;
    let days = total_minutes / (24 * 60);
    let hours = (total_minutes % (24 * 60)) / 60;
    let minutes = total_minutes % 60;
    if days >= 1 {
        format!("{}天 {:02}:{:02}", days, hours, minutes)
    } else {
        format!("{:02}:{:02}", hours, minutes)
    }
}

/// 逻辑分区信息（对齐现版 DriveInfo.GetDrives 的固定盘：Name/Label/TotalBytes/UsedBytes/Percent）。
#[derive(Debug, Clone, Default)]
pub struct LogicalDisk {
    pub name: String,
    pub label: String,
    pub total_bytes: u64,
    pub used_bytes: u64,
    pub percent: i32,
}

pub fn logical_disks() -> Vec<LogicalDisk> {
    let mut out = Vec::new();
    let mut buf = vec![0u16; 512];
    let len = unsafe { win::GetLogicalDriveStringsW(buf.len() as u32, buf.as_mut_ptr()) } as usize;
    if len == 0 {
        return out;
    }
    let len = len.min(buf.len());
    let mut start = 0usize;
    while start < len {
        let end = match buf[start..len].iter().position(|&c| c == 0) {
            Some(p) => start + p,
            None => break,
        };
        if end == start {
            break;
        }
        let root = &buf[start..=end]; // 含结尾 NUL
        let root_str = String::from_utf16_lossy(&buf[start..end]);
        let drive_type = unsafe { win::GetDriveTypeW(root.as_ptr()) };
        start = end + 1;
        if drive_type != 3 {
            // DRIVE_FIXED 以外的（可移动/光驱/网络盘）与现版一致跳过
            continue;
        }
        let mut free_avail: u64 = 0;
        let mut total: u64 = 0;
        let mut total_free: u64 = 0;
        let ok = unsafe {
            win::GetDiskFreeSpaceExW(
                root.as_ptr(),
                &mut free_avail,
                &mut total,
                &mut total_free,
            )
        };
        if ok == 0 || total == 0 {
            continue;
        }
        let mut vol_name = vec![0u16; 128];
        let mut serial: u32 = 0;
        let mut max_comp: u32 = 0;
        let mut flags: u32 = 0;
        let mut fs_name = vec![0u16; 32];
        unsafe {
            win::GetVolumeInformationW(
                root.as_ptr(),
                vol_name.as_mut_ptr(),
                vol_name.len() as u32,
                &mut serial,
                &mut max_comp,
                &mut flags,
                fs_name.as_mut_ptr(),
                fs_name.len() as u32,
            );
        }
        let vlen = vol_name.iter().position(|&c| c == 0).unwrap_or(0);
        let label = String::from_utf16_lossy(&vol_name[..vlen]);
        let used = total.saturating_sub(total_free);
        let name = root_str.trim_end_matches('\\').to_string();
        out.push(LogicalDisk {
            name,
            label,
            total_bytes: total,
            used_bytes: used,
            percent: ((100.0 * used as f64 / total as f64).round()) as i32,
        });
    }
    out
}
