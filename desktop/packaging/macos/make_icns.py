#!/usr/bin/env python3
"""Make OpenTorrent.icns from the OpenTorrent logo.

The shapes are the same as OpenTorrent make_icon.py (a 192 px grid) and
src/theme.rs logo_rgba(). Each pixel uses 3x3 samples for smooth edges.
Usage: python3 -I make_icns.py <output.icns>
"""
import os, struct, subprocess, sys, tempfile, zlib

BG, CYAN, TRAY = (15, 17, 20), (79, 195, 247), (33, 38, 45)


def sample(x, y):
    r = 42.0
    cx, cy = min(max(x, r), 192 - r), min(max(y, r), 192 - r)
    if (x - cx) ** 2 + (y - cy) ** 2 > r * r:
        return None
    col = BG
    if 60 <= y <= 104 and 88 <= x <= 104:
        col = CYAN
    dy = y - 104
    if 0 <= dy <= 34 and (abs(x - (88 - dy)) <= 8 or abs(x - (104 + dy)) <= 8):
        col = CYAN
    if 138 <= y <= 146 and 52 <= x <= 140:
        col = TRAY
    return col


def png(size):
    k, n = 192.0 / size, 3
    rows = []
    for py in range(size):
        row = bytearray([0])
        for px in range(size):
            acc, a = [0.0, 0.0, 0.0], 0
            for sy in range(n):
                for sx in range(n):
                    c = sample((px + (sx + 0.5) / n) * k, (py + (sy + 0.5) / n) * k)
                    if c:
                        a += 1
                        for i in range(3):
                            acc[i] += c[i]
            if a:
                row += bytes((round(acc[0] / a), round(acc[1] / a), round(acc[2] / a), round(a / (n * n) * 255)))
            else:
                row += b"\0\0\0\0"
        rows.append(bytes(row))

    def chunk(tag, data):
        return struct.pack(">I", len(data)) + tag + data + struct.pack(">I", zlib.crc32(tag + data) & 0xFFFFFFFF)

    ihdr = struct.pack(">IIBBBBB", size, size, 8, 6, 0, 0, 0)
    return b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", ihdr) + chunk(b"IDAT", zlib.compress(b"".join(rows), 9)) + chunk(b"IEND", b"")


def main():
    out = os.path.abspath(sys.argv[1])
    with tempfile.TemporaryDirectory() as tmp:
        iconset = os.path.join(tmp, "OpenTorrent.iconset")
        os.makedirs(iconset)
        cache = {}
        for base in (16, 32, 128, 256, 512):
            for scale in (1, 2):
                px = base * scale
                if px not in cache:
                    cache[px] = png(px)
                name = f"icon_{base}x{base}" + ("@2x" if scale == 2 else "") + ".png"
                with open(os.path.join(iconset, name), "wb") as f:
                    f.write(cache[px])
        subprocess.run(["iconutil", "-c", "icns", iconset, "-o", out], check=True)
    print("wrote", out)


if __name__ == "__main__":
    main()
