#!/usr/bin/env python3
"""Generate the TokenPulse application icon set.

Produces, from a single vector-ish description of a usage gauge:
  crates/aim-app/icons/32x32.png, 128x128.png, 128x128@2x.png, icon.ico (multi-size)
  crates/aim-app/icons/installer-header.bmp, installer-sidebar.bmp (NSIS welcome/finish art)

Pure standard library (zlib + struct) so it runs in any sandbox.
"""
import math
import os
import struct
import zlib

OUT = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "crates", "aim-app", "icons")

# Palette (matches the app's dark UI)
BG_TOP = (15, 23, 42)
BG_BOTTOM = (30, 41, 59)
TRACK = (51, 65, 85)
GREEN = (52, 211, 153)
BLUE = (96, 165, 250)
AMBER = (251, 191, 36)
WHITE = (241, 245, 249)


def lerp(a, b, t):
    return tuple(int(round(a[i] + (b[i] - a[i]) * t)) for i in range(3))


def coverage(d, edge):
    """Anti-aliasing: how much of a pixel of size `edge` lies inside distance d<0."""
    v = 0.5 - d / edge
    return 0.0 if v < 0 else 1.0 if v > 1 else v


def blend(dst, src, alpha):
    if alpha <= 0:
        return dst
    if alpha >= 1:
        return (src[0], src[1], src[2], 255 if len(src) == 3 else src[3])
    return (
        int(round(dst[0] + (src[0] - dst[0]) * alpha)),
        int(round(dst[1] + (src[1] - dst[1]) * alpha)),
        int(round(dst[2] + (src[2] - dst[2]) * alpha)),
        max(dst[3], int(round(255 * alpha))),
    )


def render_icon(size):
    """Render the gauge icon at `size`x`size` RGBA."""
    s = size
    px = [[(0, 0, 0, 0) for _ in range(s)] for _ in range(s)]
    cx = cy = s / 2.0
    radius = s * 0.44           # plate radius
    ring_r = s * 0.30           # gauge radius
    ring_w = s * 0.105          # gauge thickness
    edge = 1.0 / max(s / 64.0, 1.0)  # AA width in pixels, scaled with size

    start_angle = math.radians(135)   # gauge sweep from bottom-left (135°) ...
    sweep = math.radians(270)         # ... clockwise through the top to bottom-right
    used = 0.62                       # displayed usage fraction (decorative, 62%)

    for y in range(s):
        for x in range(s):
            p = px[y][x]
            # --- rounded plate (squircle-ish circle) ---
            dx, dy = x + 0.5 - cx, y + 0.5 - cy
            d = math.hypot(dx, dy) - radius
            a = coverage(d, edge * 2.0)
            if a > 0:
                t = min(max((y / s), 0.0), 1.0)
                p = blend(p, lerp(BG_TOP, BG_BOTTOM, t), a)
            # --- gauge track ---
            ang = math.atan2(dy, dx)
            dist = math.hypot(dx, dy)
            rel = (ang - start_angle) % (2 * math.pi)   # 0 at start, increasing clockwise
            in_sweep = rel <= sweep
            if in_sweep:
                band = abs(dist - ring_r) - ring_w / 2.0
                a = coverage(band, edge * 2.0)
                if a > 0:
                    p = blend(p, TRACK, a)
                # --- usage arc with a green→amber gradient ---
                if rel <= sweep * used:
                    if a > 0:
                        t = rel / max(sweep * used, 1e-6)
                        col = lerp(BLUE, GREEN, min(t / 0.55, 1.0)) if t < 0.55 else lerp(GREEN, AMBER, (t - 0.55) / 0.45)
                        p = blend(p, col, a)
            # --- needle ---
            if in_sweep or True:
                n_ang = start_angle + sweep * used
                nx, ny = math.cos(n_ang), math.sin(n_ang)
                proj = dx * nx + dy * ny
                perp = abs(dx * ny - dy * nx)
                if 0 <= proj <= ring_r * 0.92:
                    half = (s * 0.035) * (1.0 - 0.45 * (proj / (ring_r * 0.92)))
                    a = coverage(perp - half, edge * 2.0)
                    if a > 0:
                        p = blend(p, WHITE, a)
            # --- hub ---
            hub = math.hypot(dx, dy) - s * 0.055
            a = coverage(hub, edge * 2.0)
            if a > 0:
                p = blend(p, WHITE, a)
            px[y][x] = p
    return px


def write_png(path, px):
    h = len(px)
    w = len(px[0])
    raw = bytearray()
    for row in px:
        raw.append(0)
        for (r, g, b, a) in row:
            raw += bytes((r, g, b, a))

    def chunk(tag, data):
        return (struct.pack(">I", len(data)) + tag + data
                + struct.pack(">I", zlib.crc32(tag + data) & 0xFFFFFFFF))

    ihdr = struct.pack(">IIBBBBB", w, h, 8, 6, 0, 0, 0)
    png = (b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", ihdr)
           + chunk(b"IDAT", zlib.compress(bytes(raw), 9)) + chunk(b"IEND", b""))
    with open(path, "wb") as f:
        f.write(png)
    return png


def resize(px, size):
    """Box-filter downscale of a square RGBA image."""
    src = len(px)
    if src == size:
        return px
    out = [[(0, 0, 0, 0) for _ in range(size)] for _ in range(size)]
    ratio = src / size
    for y in range(size):
        for x in range(size):
            x0, y0 = int(x * ratio), int(y * ratio)
            x1, y1 = max(int((x + 1) * ratio), x0 + 1), max(int((y + 1) * ratio), y0 + 1)
            acc = [0, 0, 0, 0]
            n = 0
            for yy in range(y0, min(y1, src)):
                for xx in range(x0, min(x1, src)):
                    p = px[yy][xx]
                    for i in range(4):
                        acc[i] += p[i]
                    n += 1
            out[y][x] = tuple(v // n for v in acc)
    return out


def ico_entry_bmp(px):
    """Encode one icon size as a BMP (DIB) ICO entry: BGRA, bottom-up, AND mask."""
    h = w = len(px)
    header = struct.pack("<IiiHHIIiiII", 40, w, h * 2, 1, 32, 0, w * h * 4, 0, 0, 0, 0)
    body = bytearray()
    for y in range(h - 1, -1, -1):
        for x in range(w):
            r, g, b, a = px[y][x]
            body += bytes((b, g, r, a))
    mask_stride = ((w + 31) // 32) * 4
    mask = bytearray()
    for y in range(h - 1, -1, -1):
        row = bytearray(mask_stride)
        for x in range(w):
            if px[y][x][3] < 128:
                row[x // 8] |= 0x80 >> (x % 8)
        mask += row
    return header + bytes(body) + bytes(mask)


def write_ico(path, images):
    """images: list of square RGBA pixel arrays, largest first."""
    count = len(images)
    out = struct.pack("<HHH", 0, 1, count)
    blobs = [ico_entry_bmp(px) for px in images]
    offset = 6 + 16 * count
    entries = b""
    for px, blob in zip(images, blobs):
        dim = len(px)
        entries += struct.pack("<BBBBHHII", dim % 256, dim % 256, 0, 0, 1, 32, len(blob), offset)
        offset += len(blob)
    with open(path, "wb") as f:
        f.write(out + entries + b"".join(blobs))


def text_width(text, scale):
    return sum(6 if c not in " .il" else 3 for c in text) * scale


FONT = {
    "A": ["0110", "1001", "1111", "1001", "1001"], "I": ["111", "010", "010", "010", "111"],
    "U": ["1001", "1001", "1001", "1001", "0110"], "S": ["0111", "1000", "0110", "0001", "1110"],
    "A2": ["0110", "1001", "1111", "1001", "1001"], "G": ["0111", "1000", "1011", "1001", "0111"],
    "E": ["1111", "1000", "1110", "1000", "1111"], "M": ["10001", "11011", "10101", "10001", "10001"],
    "O": ["0110", "1001", "1001", "1001", "0110"], "N": ["1001", "1101", "1011", "1001", "1001"],
    "T": ["11111", "00100", "00100", "00100", "00100"], "R": ["1110", "1001", "1110", "1010", "1001"],
    "K": ["1001", "1010", "1100", "1010", "1001"], "P": ["1110", "1001", "1110", "1000", "1000"],
    "L": ["1000", "1000", "1000", "1000", "1111"],
    " ": ["00"] * 5,
}


def draw_text(px, x0, y0, text, color, scale):
    for ch in text:
        glyph = FONT.get(ch, FONT.get(" "))
        for ry, row in enumerate(glyph):
            for rx, bit in enumerate(row):
                if bit == "1":
                    for sy in range(scale):
                        for sx in range(scale):
                            yy, xx = y0 + ry * scale + sy, x0 + rx * scale + sx
                            if 0 <= yy < len(px) and 0 <= xx < len(px[0]):
                                px[yy][xx] = (color[0], color[1], color[2], 255)
        x0 += (len(glyph[0]) + 1) * scale


def write_bmp(path, px):
    h, w = len(px), len(px[0])
    stride = ((w * 3 + 3) // 4) * 4
    data = bytearray()
    for y in range(h - 1, -1, -1):
        row = bytearray()
        for x in range(w):
            r, g, b, _ = px[y][x]
            row += bytes((b, g, r))
        row += b"\x00" * (stride - len(row))
        data += row
    header = struct.pack("<2sIHHI", b"BM", 14 + 40 + len(data), 0, 0, 54)
    info = struct.pack("<IiiHHIIiiII", 40, w, h, 1, 24, 0, len(data), 2835, 2835, 0, 0)
    with open(path, "wb") as f:
        f.write(header + info + bytes(data))


def make_header():
    """NSIS MUI2 header image: 150x57."""
    w, h = 150, 57
    px = [[lerp(BG_TOP, BG_BOTTOM, y / h) + (255,) for _ in range(w)] for y in range(h)]
    icon = render_icon(44)
    for y in range(44):
        for x in range(44):
            p = icon[y][x]
            if p[3] > 8:
                dst = px[y + 7][x + 8]
                px[y + 7][x + 8] = blend(dst, p[:3], p[3] / 255.0)
    draw_text(px, 60, 18, "TOKEN", WHITE, 2)
    draw_text(px, 60, 32, "PULSE", BLUE, 2)
    return px


def make_sidebar():
    """NSIS MUI2 welcome/finish sidebar: 164x314."""
    w, h = 164, 314
    px = [[lerp(BG_TOP, (2, 6, 23), y / h) + (255,) for _ in range(w)] for y in range(h)]
    icon = render_icon(120)
    for y in range(120):
        for x in range(120):
            p = icon[y][x]
            if p[3] > 8:
                px[y + 40][x + 22] = blend(px[y + 40][x + 22], p[:3], p[3] / 255.0)
    draw_text(px, 22, 180, "TOKEN", WHITE, 3)
    draw_text(px, 22, 200, "PULSE", GREEN, 3)
    return px


def main():
    os.makedirs(OUT, exist_ok=True)
    base = render_icon(256)
    write_png(os.path.join(OUT, "128x128@2x.png"), resize(base, 256))
    write_png(os.path.join(OUT, "128x128.png"), resize(base, 128))
    write_png(os.path.join(OUT, "32x32.png"), resize(base, 32))
    write_png(os.path.join(OUT, "icon-source-512.png"), render_icon(512))
    ico_images = [resize(base, s) for s in (256, 128, 64, 48, 32, 24, 16)]
    write_ico(os.path.join(OUT, "icon.ico"), ico_images)
    write_bmp(os.path.join(OUT, "installer-header.bmp"), make_header())
    write_bmp(os.path.join(OUT, "installer-sidebar.bmp"), make_sidebar())
    for name in sorted(os.listdir(OUT)):
        print(f"{name:26s} {os.path.getsize(os.path.join(OUT, name)):>8d} bytes")


if __name__ == "__main__":
    main()
