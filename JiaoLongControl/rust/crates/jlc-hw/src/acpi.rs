//! 从 ACPI DSDT 解析 EC 物理内存映射窗口（如宝龙达平台 `OperationRegion(ECF2, SystemMemory, 0xFE800400, 0xFF)`）。
//!
//! 思路：EC 设备（H_EC）内声明的 SystemMemory OperationRegion 紧跟一个同名字段表，
//! 字段里 TSR1..TSR9 的位偏移与 EC RAM 地址一一对应（TSR1 = 0x8417）。
//! 找到含 `TSR1` 的 SystemMemory 区域即可推出：`物理地址 = phys_base + (ec_addr - ec_base)`。
//!
//! 解析失败/不存在时返回 None，调用方回退到 KBC 端口读取（不 panic、不影响原有路径）。

use std::ffi::c_void;

const PROVIDER_ACPI: u32 = 0x4143_5049; // 'ACPI'
const TABLE_DSDT: u32 = 0x5444_5344; // "DSDT" little-endian
const MAX_TABLE_SIZE: u32 = 4 * 1024 * 1024;
/// ACPI 规范固定：H_EC 的 TSR1 位于 EC RAM 0x8417。
const TSR1_EC_ADDR: u16 = 0x8417;

#[link(name = "kernel32")]
extern "system" {
    fn GetSystemFirmwareTable(provider: u32, table_id: u32, buffer: *mut c_void, size: u32) -> u32;
}

/// 解析得到的 EC 内存窗口。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EcMemWindow {
    /// 窗口起始物理地址
    pub phys_base: u64,
    /// 窗口长度（字节）
    pub len: u32,
    /// 窗口偏移 0 对应的 EC 地址（本机为 0x8400）
    pub ec_base: u16,
}

impl EcMemWindow {
    /// 该 EC 地址是否可直接走内存窗口；是则返回窗口内偏移。
    pub fn offset_of(&self, ec_addr: u16) -> Option<usize> {
        if ec_addr < self.ec_base {
            return None;
        }
        let off = (ec_addr - self.ec_base) as usize;
        if off < self.len as usize {
            Some(off)
        } else {
            None
        }
    }
}

/// 读取本机 DSDT 并解析 EC 内存窗口。
pub fn discover() -> Option<EcMemWindow> {
    let size = unsafe { GetSystemFirmwareTable(PROVIDER_ACPI, TABLE_DSDT, std::ptr::null_mut(), 0) };
    if size == 0 || size > MAX_TABLE_SIZE {
        return None;
    }
    let mut buf = vec![0u8; size as usize];
    let got = unsafe {
        GetSystemFirmwareTable(
            PROVIDER_ACPI,
            TABLE_DSDT,
            buf.as_mut_ptr() as *mut c_void,
            size,
        )
    };
    if got == 0 || got > size {
        return None;
    }
    buf.truncate(got as usize);
    parse_dsdt(&buf)
}

/// 在 DSDT 原始字节中查找 EC 内存窗口（纯函数，便于单测）。
pub fn parse_dsdt(dsdt: &[u8]) -> Option<EcMemWindow> {
    let mut i = 0usize;
    while i + 12 <= dsdt.len() {
        // OperationRegionOp = 0x5B 0x80
        if dsdt[i] != 0x5B || dsdt[i + 1] != 0x80 {
            i += 1;
            continue;
        }
        let name = &dsdt[i + 2..i + 6];
        if !is_name_seg(name) {
            i += 1;
            continue;
        }
        // RegionSpace: 0 = SystemMemory
        if dsdt[i + 6] != 0 {
            i += 1;
            continue;
        }
        let Some((phys_base, next)) = read_integer(dsdt, i + 7) else {
            i += 1;
            continue;
        };
        let Some((len, _)) = read_integer(dsdt, next) else {
            i += 1;
            continue;
        };
        if phys_base == 0 || len == 0 || len > 0x10_0000 {
            i += 1;
            continue;
        }
        // 紧随其后的 Field 必须引用同一 Region 名，且字段表中含 TSR1
        if let Some(bit_off) = find_field_tsr1_offset(dsdt, next, name) {
            if bit_off % 8 == 0 {
                let byte_off = bit_off / 8;
                if byte_off <= TSR1_EC_ADDR as usize {
                    return Some(EcMemWindow {
                        phys_base,
                        len: len as u32,
                        ec_base: TSR1_EC_ADDR - byte_off as u16,
                    });
                }
            }
        }
        i += 1;
    }
    None
}

fn is_name_seg(b: &[u8]) -> bool {
    if b.len() != 4 {
        return false;
    }
    let lead_ok = matches!(b[0], b'A'..=b'Z' | b'_');
    let rest_ok = b[1..]
        .iter()
        .all(|&c| matches!(c, b'A'..=b'Z' | b'0'..=b'9' | b'_'));
    lead_ok && rest_ok
}

/// 读取 AML 整数常量 TermArg；返回 (值, 下一个字节位置)。仅接受简单整数 opcode。
fn read_integer(data: &[u8], pos: usize) -> Option<(u64, usize)> {
    let op = *data.get(pos)?;
    match op {
        0x00 => Some((0, pos + 1)), // ZeroOp
        0x01 => Some((1, pos + 1)), // OneOp
        0x0A => {
            let v = *data.get(pos + 1)?;
            Some((v as u64, pos + 2))
        }
        0x0B => {
            let b = data.get(pos + 1..pos + 3)?;
            Some((u16::from_le_bytes([b[0], b[1]]) as u64, pos + 3))
        }
        0x0C => {
            let b = data.get(pos + 1..pos + 5)?;
            Some((u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as u64, pos + 5))
        }
        0x0D => {
            let b = data.get(pos + 1..pos + 9)?;
            Some((
                u64::from_le_bytes([b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]]),
                pos + 9,
            ))
        }
        _ => None,
    }
}

/// 解码 AML PkgLength（返回 (长度值, 编码占用的字节数)）。
fn read_pkg_length(data: &[u8], pos: usize) -> Option<(usize, usize)> {
    let lead = *data.get(pos)?;
    let extra = (lead >> 6) as usize;
    match extra {
        0 => Some(((lead & 0x3F) as usize, 1)),
        1 => {
            let b1 = *data.get(pos + 1)?;
            Some((((lead & 0x0F) as usize) | ((b1 as usize) << 4), 2))
        }
        2 => {
            let b = data.get(pos + 1..pos + 3)?;
            Some((
                ((lead & 0x0F) as usize) | ((b[0] as usize) << 4) | ((b[1] as usize) << 12),
                3,
            ))
        }
        _ => {
            let b = data.get(pos + 1..pos + 4)?;
            Some((
                ((lead & 0x0F) as usize)
                    | ((b[0] as usize) << 4)
                    | ((b[1] as usize) << 12)
                    | ((b[2] as usize) << 20),
                4,
            ))
        }
    }
}

/// 在 region 定义之后查找引用该 region 的 Field（5B 81 name ...），返回 TSR1 字段的位偏移。
fn find_field_tsr1_offset(dsdt: &[u8], search_from: usize, region: &[u8]) -> Option<usize> {
    let end = dsdt.len().min(search_from.saturating_add(8192));
    let mut p = search_from;
    while p + 8 < end {
        if dsdt[p] != 0x5B || dsdt[p + 1] != 0x81 {
            p += 1;
            continue;
        }
        let (plen, pk_bytes) = match read_pkg_length(dsdt, p + 2) {
            Some(v) => v,
            None => {
                p += 1;
                continue;
            }
        };
        let name_at = p + 2 + pk_bytes;
        let Some(name) = dsdt.get(name_at..name_at + 4) else {
            p += 1;
            continue;
        };
        if name != region {
            p += 1;
            continue;
        }
        // PkgLength 从 lead 字节起算，包体结束位置 = (p + 2) + plen
        let field_end = (p + 2).saturating_add(plen);
        if field_end > dsdt.len() || field_end <= name_at + 5 {
            p += 1;
            continue;
        }
        // field list 起点 = NameSeg + Flags(1)
        let list_start = name_at + 5;
        if let Some(off) = parse_field_tsr1(&dsdt[list_start..field_end]) {
            return Some(off);
        }
        p = field_end.max(p + 1);
    }
    None
}

/// 解析 FieldList，返回 TSR1 字段的位偏移。
fn parse_field_tsr1(list: &[u8]) -> Option<usize> {
    let mut pos = 0usize;
    let mut bit = 0usize;
    while pos < list.len() {
        let t = list[pos];
        match t {
            0x00 => {
                // ReservedField: 0x00 + PkgLength（位宽）
                let (n, used) = read_pkg_length(list, pos + 1)?;
                bit = bit.checked_add(n)?;
                pos += 1 + used;
            }
            0x01 => {
                // AccessField: 0x01 + AccessType + AccessAttrib
                if pos + 3 > list.len() {
                    return None;
                }
                pos += 3;
            }
            0x03 => {
                // ExtendedAccessField: 0x03 + AccessType + AccessAttrib + AccessLength
                if pos + 4 > list.len() {
                    return None;
                }
                pos += 4;
            }
            0x02 => return None, // ConnectField 罕见，直接放弃避免解析错位
            _ => {
                // NamedField: NameSeg(4) + PkgLength（位宽）
                if pos + 5 > list.len() {
                    return None;
                }
                let name = &list[pos..pos + 4];
                if !is_name_seg(name) {
                    return None;
                }
                let (width, used) = read_pkg_length(list, pos + 4)?;
                if name == b"TSR1" {
                    return Some(bit);
                }
                bit = bit.checked_add(width)?;
                pos += 4 + used;
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn build_fake_dsdt(field_offset_bytes: usize) -> Vec<u8> {
        let mut out = vec![0u8; 64]; // 任意前缀
        // OperationRegion (ECF2, SystemMemory, 0xFE800400, 0xFF)
        out.extend_from_slice(&[0x5B, 0x80]);
        out.extend_from_slice(b"ECF2");
        out.push(0x00);
        out.push(0x0C);
        out.extend_from_slice(&0xFE80_0400u32.to_le_bytes());
        out.push(0x0A);
        out.push(0xFF);
        // Field (ECF2, ByteAcc, NoLock, Preserve)
        let mut list = Vec::new();
        // 前置保留位：field_offset_bytes 个字节（按位编码 ReservedField）
        let bits = field_offset_bytes * 8;
        if bits > 0 {
            list.push(0x00);
            if bits <= 0x3F {
                list.push(bits as u8);
            } else {
                list.push(0x40 | ((bits & 0x0F) as u8));
                list.push((bits >> 4) as u8);
            }
        }
        list.extend_from_slice(b"TSR1");
        list.push(0x08);
        list.extend_from_slice(b"TSR2");
        list.push(0x08);
        let body_len = 4 + 1 + list.len(); // name + flags + list
        let plen = 1 + body_len;
        assert!(plen < 0x40, "测试数据保持在单字节 PkgLength 内");
        out.extend_from_slice(&[0x5B, 0x81, plen as u8]);
        out.extend_from_slice(b"ECF2");
        out.push(0x11);
        out.extend_from_slice(&list);
        out
    }

    #[test]
    fn parses_ec_memory_window() {
        let dsdt = build_fake_dsdt(0x17);
        let w = parse_dsdt(&dsdt).expect("应解析出 EC 窗口");
        assert_eq!(w.phys_base, 0xFE80_0400);
        assert_eq!(w.len, 0xFF);
        assert_eq!(w.ec_base, 0x8400);
        assert_eq!(w.offset_of(0x841C), Some(0x1C));
        assert_eq!(w.offset_of(0x8400), Some(0));
        assert_eq!(w.offset_of(0x83FF), None);
        assert_eq!(w.offset_of(0x84FE), Some(0xFE));
        assert_eq!(w.offset_of(0x84FF), None);
    }

    #[test]
    fn derives_ec_base_from_field_offset() {
        let dsdt = build_fake_dsdt(0x10);
        let w = parse_dsdt(&dsdt).expect("应解析出 EC 窗口");
        assert_eq!(w.ec_base, 0x8407);
        assert_eq!(w.offset_of(0x8417), Some(0x10));
    }

    #[test]
    fn ignores_non_system_memory_regions() {
        let mut dsdt = build_fake_dsdt(0x17);
        // 把 RegionSpace 改成 EmbeddedControl(3)：应拒绝
        let space_pos = dsdt
            .windows(5)
            .position(|w| w == b"ECF2\x00".as_slice())
            .unwrap()
            + 4;
        dsdt[space_pos] = 0x03;
        assert!(parse_dsdt(&dsdt).is_none());
    }
}
