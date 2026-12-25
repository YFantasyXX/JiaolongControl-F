# -*- coding: utf-8 -*-
"""生成 Inno Setup 品牌向导图 (纯标准库, 无需 Pillow):
  installer-assets/wizard-side.bmp   164x314 左侧竖幅
  installer-assets/wizard-small.bmp  55x55   右上角标
图标取自 jiaolong-ice/icons/icon.ico 内嵌 256x256 PNG 帧，版本取自 JiaoLongControl/VERSION。
"""
import ctypes
import ctypes.wintypes as wt
import os
import struct
import zlib

ROOT = os.path.dirname(os.path.abspath(__file__))
ICO = os.path.join(ROOT, "..", "JiaoLongControl", "rust", "crates", "jiaolong-ice", "icons", "icon.ico")
VERSION_FILE = os.path.join(ROOT, "..", "JiaoLongControl", "VERSION")
OUT = os.path.join(ROOT, "installer-assets")


def read_version():
    try:
        with open(VERSION_FILE, encoding="utf-8-sig") as f:
            return f.read().strip().lstrip("vV")
    except OSError:
        return ""


def read_ico_png(path):
    d = open(path, "rb").read()
    _, _, n = struct.unpack_from("<HHH", d, 0)
    best = None
    for i in range(n):
        w, h, _, _, _, bpp, sz, off = struct.unpack_from("<BBBBHHII", d, 6 + i * 16)
        w = w or 256
        if d[off:off + 8] == b"\x89PNG\r\n\x1a\n" and (best is None or w > best[0]):
            best = (w, d[off:off + sz])
    if not best:
        raise RuntimeError("app.ico 里没有 PNG 帧")
    return best[1]


def decode_png(data):
    assert data[:8] == b"\x89PNG\r\n\x1a\n"
    pos = 8
    idat = b""
    w = h = bit = ctype = 0
    while pos < len(data):
        ln, typ = struct.unpack_from(">I4s", data, pos)
        chunk = data[pos + 8:pos + 8 + ln]
        pos += 12 + ln
        if typ == b"IHDR":
            w, h, bit, ctype, _, _, inter = struct.unpack(">IIBBBBB", chunk)
            assert bit == 8 and inter == 0, (bit, inter)
        elif typ == b"IDAT":
            idat += chunk
        elif typ == b"IEND":
            break
    raw = zlib.decompress(idat)
    bpp = {0: 1, 2: 3, 3: 1, 4: 2, 6: 4}[ctype]
    stride = w * bpp
    rows = []
    prev = bytearray(stride)
    p = 0
    for _ in range(h):
        f = raw[p]
        p += 1
        cur = bytearray(raw[p:p + stride])
        p += stride
        for x in range(stride):
            a = cur[x - bpp] if x >= bpp else 0
            b = prev[x]
            c = prev[x - bpp] if x >= bpp else 0
            if f == 1:
                cur[x] = (cur[x] + a) & 255
            elif f == 2:
                cur[x] = (cur[x] + b) & 255
            elif f == 3:
                cur[x] = (cur[x] + ((a + b) >> 1)) & 255
            elif f == 4:
                pa = abs(b - c); pb = abs(a - c); pc = abs(a + b - 2 * c)
                pr = a if pa <= pb and pa <= pc else (b if pb <= pc else c)
                cur[x] = (cur[x] + pr) & 255
        rows.append(bytes(cur))
        prev = cur
    # 解成 RGBA; 调色板/灰度图不支持(该 ico 为 RGBA)
    assert ctype in (2, 6), ctype
    out = []
    for row in rows:
        if bpp == 4:
            out.append([(row[i * 4], row[i * 4 + 1], row[i * 4 + 2], row[i * 4 + 3]) for i in range(w)])
        else:
            out.append([(row[i * 3], row[i * 3 + 1], row[i * 3 + 2], 255) for i in range(w)])
    return w, h, out


def resize(img, tw, th):
    w, h, px = img
    res = []
    for y in range(th):
        y0 = y * h / th
        y1 = (y + 1) * h / th
        row = []
        for x in range(tw):
            x0 = x * w / tw
            x1 = (x + 1) * w / tw
            # 预乘 alpha 做面积平均, 避免边缘发黑
            sr = sg = sb = sa = wt = 0.0
            iy0, iy1 = int(y0), max(int(y0) + 1, int(y1 + 0.999))
            for yy in range(min(iy0, h - 1), min(iy1, h)):
                cy = min(yy + 1, y1) - max(yy, y0)
                if cy <= 0:
                    continue
                ix0, ix1 = int(x0), max(int(x0) + 1, int(x1 + 0.999))
                for xx in range(min(ix0, w - 1), min(ix1, w)):
                    cx = min(xx + 1, x1) - max(xx, x0)
                    if cx <= 0:
                        continue
                    a = cx * cy
                    r, g, b, al = px[yy][xx]
                    f = al / 255.0
                    sr += r * f * a; sg += g * f * a; sb += b * f * a
                    sa += al * a; wt += a
            if wt == 0:
                row.append((0, 0, 0, 0))
            else:
                a = sa / wt
                if sa > 0:
                    row.append((int(sr / sa * 255), int(sg / sa * 255), int(sb / sa * 255), int(a)))
                else:
                    row.append((0, 0, 0, 0))
        res.append(row)
    return tw, th, res


def text_mask(text, px, bold, face="Segoe UI"):
    gdi32 = ctypes.windll.gdi32
    class BITMAPINFOHEADER(ctypes.Structure):
        _fields_ = [("biSize", wt.DWORD), ("biWidth", wt.LONG), ("biHeight", wt.LONG),
                    ("biPlanes", wt.WORD), ("biBitCount", wt.WORD), ("biCompression", wt.DWORD),
                    ("biSizeImage", wt.DWORD), ("biXPelsPerMeter", wt.LONG),
                    ("biYPelsPerMeter", wt.LONG), ("biClrUsed", wt.DWORD), ("biClrImportant", wt.DWORD)]

    class BITMAPINFO(ctypes.Structure):
        _fields_ = [("bmiHeader", BITMAPINFOHEADER), ("bmiColors", wt.DWORD * 3)]

    W = px * len(text) + 40
    H = px * 3 + 20
    hdc = gdi32.CreateCompatibleDC(0)
    bmi = BITMAPINFO()
    bh = bmi.bmiHeader
    bh.biSize = ctypes.sizeof(BITMAPINFOHEADER); bh.biWidth = W; bh.biHeight = -H
    bh.biPlanes = 1; bh.biBitCount = 32
    bits = ctypes.c_void_p()
    hbmp = gdi32.CreateDIBSection(hdc, ctypes.byref(bmi), 0, ctypes.byref(bits), 0, 0)
    gdi32.SelectObject(hdc, hbmp)
    hf = gdi32.CreateFontW(-px, 0, 0, 0, 700 if bold else 400, 0, 0, 0, 1, 0, 0, 4, 0, face)
    gdi32.SelectObject(hdc, hf)
    gdi32.SetBkMode(hdc, 1)
    gdi32.SetTextColor(hdc, 0x00FFFFFF)
    sz = wt.SIZE()
    gdi32.GetTextExtentPoint32W(hdc, text, len(text), ctypes.byref(sz))
    gdi32.TextOutW(hdc, 4, 4, text, len(text))
    gdi32.GdiFlush()
    buf = (ctypes.c_ubyte * (W * H * 4)).from_address(bits.value)
    bw, bhgt = sz.cx, sz.cy
    mask = []
    for y in range(bhgt):
        row = []
        for x in range(bw):
            i = ((y + 4) * W + (x + 4)) * 4
            row.append(max(buf[i], buf[i + 1], buf[i + 2]))
        mask.append(row)
    gdi32.DeleteObject(hf); gdi32.DeleteObject(hbmp); gdi32.DeleteDC(hdc)
    return bw, bhgt, mask


class Canvas:
    def __init__(self, w, h):
        self.w, self.h = w, h
        self.px = [[[0.0, 0.0, 0.0] for _ in range(w)] for _ in range(h)]

    def fill_vgrad(self, top, bottom):
        for y in range(self.h):
            t = y / max(1, self.h - 1)
            r = top[0] + (bottom[0] - top[0]) * t
            g = top[1] + (bottom[1] - top[1]) * t
            b = top[2] + (bottom[2] - top[2]) * t
            row = self.px[y]
            for x in range(self.w):
                row[x][0], row[x][1], row[x][2] = r, g, b

    def glow(self, cx, cy, radius, color, strength):
        r, g, b = color
        for y in range(self.h):
            dy = (y - cy) / radius
            for x in range(self.w):
                dx = (x - cx) / radius
                d = (dx * dx + dy * dy) ** 0.5
                if d >= 1:
                    continue
                # 平滑衰减, 近似径向渐变
                t = (1 - d) ** 2 * strength
                p = self.px[y][x]
                p[0] += (r - p[0]) * t
                p[1] += (g - p[1]) * t
                p[2] += (b - p[2]) * t

    def hline(self, y, x0, x1, c0, c1=None):
        if c1 is None:
            c1 = c0
        span = max(1, x1 - x0)
        for x in range(x0, x1):
            t = (x - x0) / span
            p = self.px[y][x]
            col = [c0[i] + (c1[i] - c0[i]) * t for i in range(3)]
            p[0], p[1], p[2] = col

    def round_rect(self, x0, y0, x1, y1, rad, fill, alpha=255, border=None, border_alpha=255, bw=1.0):
        """抗锯齿圆角矩形：纯色填充 + 可选描边。坐标为像素。"""
        r, g, b = fill
        for y in range(max(0, int(y0)), min(self.h, int(y1) + 1)):
            cy = y + 0.5
            for x in range(max(0, int(x0)), min(self.w, int(x1) + 1)):
                cx = x + 0.5
                # 到圆角矩形边界的距离（正数在内）
                dx = max(x0 + rad - cx, cx - (x1 - rad), 0.0)
                dy = max(y0 + rad - cy, cy - (y1 - rad), 0.0)
                dist = (dx * dx + dy * dy) ** 0.5
                cov = max(0.0, min(1.0, rad - dist + 0.5))
                inside_rect = (x0 - 0.5 <= cx <= x1 + 0.5) and (y0 - 0.5 <= cy <= y1 + 0.5)
                if not inside_rect:
                    continue
                if cov <= 0:
                    continue
                if border is not None:
                    # 描边：外缘 bw 像素
                    inner = max(0.0, min(1.0, rad - (dist + bw) + 0.5))
                    edge = max(0.0, cov - inner)
                    if edge > 0:
                        self.blend_rgba(x, y, border[0], border[1], border[2], int(border_alpha * edge))
                    if inner > 0:
                        self.blend_rgba(x, y, r, g, b, int(alpha * inner))
                else:
                    self.blend_rgba(x, y, r, g, b, int(alpha * cov))

    def blend_rgba(self, x, y, r, g, b, a):
        if not (0 <= x < self.w and 0 <= y < self.h) or a <= 0:
            return
        f = a / 255.0
        p = self.px[y][x]
        p[0] += (r - p[0]) * f
        p[1] += (g - p[1]) * f
        p[2] += (b - p[2]) * f

    def draw_icon(self, icon, ox, oy, size, radius=0):
        icon = resize(icon, size, size)
        _, _, px = icon
        for y in range(size):
            for x in range(size):
                r, g, b, a = px[y][x]
                if radius > 0:
                    # 圆角矩形边缘覆盖率 (1px 抗锯齿)
                    cx = x + 0.5
                    cy = y + 0.5
                    dx = max(radius - cx, cx - (size - radius), 0)
                    dy = max(radius - cy, cy - (size - radius), 0)
                    cov = (radius + 0.5) - (dx * dx + dy * dy) ** 0.5
                    a = int(a * max(0.0, min(1.0, cov)))
                self.blend_rgba(ox + x, oy + y, r, g, b, a)

    def draw_text(self, text, cy, px, color, bold=False, face="Segoe UI", alpha=255):
        """用 GDI 把白字画进 32bpp DIB, 以亮度当 alpha 掩码混到画布 (无需 Pillow)。"""
        px = int(round(px))
        w, h, mask = text_mask(text, px, bold, face)
        ox = (self.w - w) // 2
        for y in range(h):
            row = mask[y]
            for x in range(w):
                a = row[x]
                if a <= 0:
                    continue
                self.blend_rgba(ox + x, cy + y, color[0], color[1], color[2], a * alpha // 255)

    def save_bmp(self, path):
        row_bytes = self.w * 3
        pad = (4 - row_bytes % 4) % 4
        data = bytearray()
        for y in range(self.h - 1, -1, -1):
            for x in range(self.w):
                r, g, b = self.px[y][x]
                data += bytes((max(0, min(255, int(b))), max(0, min(255, int(g))), max(0, min(255, int(r)))))
            data += b"\x00" * pad
        filesize = 54 + len(data)
        hdr = b"BM" + struct.pack("<IHHI", filesize, 0, 0, 54)
        dib = struct.pack("<IiiHHIIiiII", 40, self.w, self.h, 1, 24, 0, len(data), 2835, 2835, 0, 0)
        with open(path, "wb") as f:
            f.write(hdr + dib + data)


def save_bmp32(path, w, h, rgba_rows):
    """32 位 BMP (BITMAPV4HEADER + BI_BITFIELDS + alpha 掩码, 直通 alpha)。
    与 Paint.NET 导出的透明 32 位 BMP 一致, Inno Setup 配 WizardImageAlphaFormat=defined 使用。"""
    data = bytearray()
    for y in range(h - 1, -1, -1):
        row = rgba_rows[y]
        for x in range(w):
            r, g, b, a = row[x]
            data += bytes((b, g, r, a))
    offset = 14 + 108
    filesize = offset + len(data)
    hdr = b"BM" + struct.pack("<IHHI", filesize, 0, 0, offset)
    v4 = struct.pack("<IiiHHIIiiII", 108, w, h, 1, 32, 3, len(data), 2835, 2835, 0, 0)
    v4 += struct.pack("<IIII", 0x00FF0000, 0x0000FF00, 0x000000FF, 0xFF000000)
    v4 += struct.pack("<I", 0x73524742)  # LCS_sRGB
    v4 += b"\x00" * 36                  # CIEXYZTRIPLE endpoints
    v4 += struct.pack("<III", 0, 0, 0)  # gamma RGB
    assert len(v4) == 108
    with open(path, "wb") as f:
        f.write(hdr + v4 + data)


def main():
    os.makedirs(OUT, exist_ok=True)
    icon = decode_png(read_ico_png(ICO))
    version = read_version()

    # 4x 超采样: Inno Setup 会按系统 DPI 缩放向导图, 直接生成 164x314 在 125%/150% 缩放下文字会发虚。
    # 生成 4 倍分辨率让 Inno 缩小显示, 各 DPI 下文字保持锐利。
    S = 4
    sc = lambda v: v * S
    CN = "Microsoft YaHei UI"

    # ---------- 左侧竖幅 164x314 ----------
    c = Canvas(sc(164), sc(314))
    c.fill_vgrad((11, 14, 31), (6, 8, 16))
    c.glow(sc(142), sc(6), sc(128), (139, 92, 246), 0.38)
    c.glow(sc(0), sc(310), sc(128), (59, 130, 246), 0.26)
    c.glow(sc(82), sc(84), sc(78), (139, 92, 246), 0.20)
    # 顶部细渐变亮线
    c.hline(sc(0), 0, sc(164), (167, 139, 250), (59, 130, 246))
    c.hline(sc(1), 0, sc(164), (110, 72, 200), (46, 105, 200))
    c.hline(sc(2), 0, sc(164), (30, 24, 62), (18, 32, 70))

    # 应用图标：圆角 + 柔和底光 + 细描边
    c.round_rect(sc(39), sc(43), sc(125), sc(129), sc(20), (139, 92, 246), alpha=0, border=(167, 139, 250), border_alpha=90, bw=sc(1.0))
    c.draw_icon(icon, sc(40), sc(44), sc(84), radius=sc(19))

    # 标题
    c.draw_text("JiaoLong", sc(137), sc(22), (255, 255, 255), bold=True, face="Segoe UI")
    c.draw_text("Control", sc(166), sc(15), (196, 181, 253), bold=False, face="Segoe UI")
    # 渐变分隔线
    c.hline(sc(190), sc(54), sc(82), (139, 92, 246), (59, 130, 246))
    c.hline(sc(190), sc(82), sc(110), (59, 130, 246), (139, 92, 246))
    # 中文标语
    c.draw_text("硬件调校 · 散热控制", sc(204), sc(9), (176, 190, 214), bold=True, face=CN)
    c.draw_text("Ryzen SMU · EC · RGB", sc(220), sc(8), (124, 138, 163), face="Segoe UI")

    # 版本胶囊
    if version:
        c.round_rect(sc(47), sc(242), sc(117), sc(263), sc(10), (139, 92, 246), alpha=42,
                     border=(167, 139, 250), border_alpha=120, bw=sc(0.8))
        c.draw_text("v" + version, sc(247), sc(8.5), (214, 205, 255), face="Segoe UI")
    # 底部品牌与细线
    c.hline(sc(282), sc(20), sc(144), (28, 34, 62), (14, 18, 36))
    c.draw_text("YFantasyXX", sc(292), sc(8.5), (118, 132, 156), alpha=225, face="Segoe UI")
    c.save_bmp(os.path.join(OUT, "wizard-side.bmp"))

    # ---------- 右上角标 55x55: 透明底 32 位 BMP + 圆角图标 ----------
    size = sc(55)
    icon_px = sc(45)
    ico = resize(icon, icon_px, icon_px)
    _, _, ipx = ico
    rows = [[(255, 255, 255, 0) for _ in range(size)] for _ in range(size)]
    radius = sc(10)
    pad = sc(5)
    for y in range(icon_px):
        for x in range(icon_px):
            r, g, b, a = ipx[y][x]
            cx, cy = x + 0.5, y + 0.5
            dx = max(radius - cx, cx - (icon_px - radius), 0)
            dy = max(radius - cy, cy - (icon_px - radius), 0)
            cov = max(0.0, min(1.0, (radius + 0.5) - (dx * dx + dy * dy) ** 0.5))
            aa = int(a * cov)
            if aa > 0:
                rows[pad + y][pad + x] = (r, g, b, aa)
    save_bmp32(os.path.join(OUT, "wizard-small.bmp"), size, size, rows)
    print("ok", version, os.listdir(OUT))


if __name__ == "__main__":
    main()
