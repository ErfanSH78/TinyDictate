"""Generate the 32x32 RGBA tray icon (ICO with one 32bpp image)."""
import math
import os
import struct
import sys

SIZE = 32
SS = 4  # supersampling factor


def in_rounded_rect(x, y, r):
    if x < r and y < r:
        return (x - r) ** 2 + (y - r) ** 2 <= r * r
    if x > SIZE - r and y < r:
        return (x - (SIZE - r)) ** 2 + (y - r) ** 2 <= r * r
    if x < r and y > SIZE - r:
        return (x - r) ** 2 + (y - (SIZE - r)) ** 2 <= r * r
    if x > SIZE - r and y > SIZE - r:
        return (x - (SIZE - r)) ** 2 + (y - (SIZE - r)) ** 2 <= r * r
    return True


def mic_alpha(x, y):
    """Coverage (0..1) of the white microphone glyph at pixel (x, y)."""
    # capsule body: x in [11, 21], y in [5, 18], rounded ends radius 5
    if 11 <= x <= 21 and 5 <= y <= 18:
        if y < 10:
            if (x - 16) ** 2 + (y - 10) ** 2 <= 25:
                return 1.0
        elif y > 13:
            if (x - 16) ** 2 + (y - 13) ** 2 <= 25:
                return 1.0
        else:
            return 1.0
    # U-shaped holder: ring centered (16, 14), radius 8, stroke 2, only lower half
    d = math.hypot(x - 16, y - 14)
    if y >= 14 and 7 <= d <= 9:
        return 1.0
    # stem
    if 15 <= x <= 17 and 22 <= y <= 27:
        return 1.0
    # base line
    if 10 <= x <= 22 and 26 <= y <= 28:
        return 1.0
    return 0.0


def render():
    bg = (124, 58, 237)  # violet
    pixels = []
    for py in range(SIZE):
        row = []
        for px in range(SIZE):
            cov_bg = 0
            cov_fg = 0
            for sy in range(SS):
                for sx in range(SS):
                    x = px + (sx + 0.5) / SS
                    y = py + (sy + 0.5) / SS
                    if in_rounded_rect(x, y, 7):
                        cov_bg += 1
                        if mic_alpha(x, y) > 0.5:
                            cov_fg += 1
            total = SS * SS
            a_frac = cov_bg / total
            f_frac = cov_fg / total
            if a_frac <= 0:
                row.append((0, 0, 0, 0))
                continue
            # blend white glyph over violet background
            r = bg[0] * (1 - f_frac / a_frac) + 255 * (f_frac / a_frac)
            g = bg[1] * (1 - f_frac / a_frac) + 255 * (f_frac / a_frac)
            b = bg[2] * (1 - f_frac / a_frac) + 255 * (f_frac / a_frac)
            row.append((int(round(b)), int(round(g)), int(round(r)), int(round(a_frac * 255))))
        pixels.append(row)
    return pixels


def write_ico(path, pixels):
    # XOR bitmap: bottom-up BGRA
    xor = bytearray()
    for row in reversed(pixels):
        for (b, g, r, a) in row:
            xor += bytes((b, g, r, a))
    # AND mask: 32 rows, 4 bytes each, all zero (alpha channel defines shape)
    and_mask = bytearray(32 * 4)
    header = struct.pack(
        "<IiiHHIIiiII",
        40,          # biSize
        SIZE,        # biWidth
        SIZE * 2,    # biHeight (XOR + AND)
        1,           # biPlanes
        32,          # biBitCount
        0,           # biCompression (BI_RGB)
        len(xor) + len(and_mask),
        0, 0, 0, 0,
    )
    image = header + bytes(xor) + bytes(and_mask)
    icondir = struct.pack("<HHH", 0, 1, 1)
    entry = struct.pack("<BBBBHHII", SIZE, SIZE, 0, 0, 1, 32, len(image), len(icondir) + 16)
    with open(path, "wb") as f:
        f.write(icondir + entry + image)


if __name__ == "__main__":
    out = sys.argv[1] if len(sys.argv) > 1 else os.path.join(os.path.dirname(__file__), "..", "assets", "icon.ico")
    os.makedirs(os.path.dirname(os.path.abspath(out)), exist_ok=True)
    write_ico(out, render())
    print("wrote", os.path.abspath(out), os.path.getsize(out), "bytes")
