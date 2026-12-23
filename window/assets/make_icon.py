"""Draws the app icon (a prompt: chevron and cursor). Run from this folder: python make_icon.py"""
import struct, zlib

BG, CHEVRON, CURSOR = (24, 25, 28), (222, 224, 229), (120, 190, 160)

def near(px, py, ax, ay, bx, by, r):
    dx, dy = bx - ax, by - ay
    t = max(0, min(1, ((px - ax) * dx + (py - ay) * dy) / (dx * dx + dy * dy)))
    return (px - ax - t * dx) ** 2 + (py - ay - t * dy) ** 2 <= r * r

def sample(x, y):
    qx, qy = max(abs(x - .5) - .28, 0), max(abs(y - .5) - .28, 0)
    if qx * qx + qy * qy > .2 ** 2:
        return (0, 0, 0, 0)
    if near(x, y, .27, .33, .44, .5, .05) or near(x, y, .44, .5, .27, .67, .05):
        return (*CHEVRON, 255)
    if near(x, y, .56, .67, .73, .67, .05):
        return (*CURSOR, 255)
    return (*BG, 255)

def pixels(n, ss=6):
    rows = []
    for y in range(n):
        row = []
        for x in range(n):
            hits = [sample((x + (i + .5) / ss) / n, (y + (j + .5) / ss) / n) for i in range(ss) for j in range(ss)]
            alpha = sum(h[3] for h in hits)
            rgb = [sum(h[c] * h[3] for h in hits) // alpha if alpha else 0 for c in range(3)]
            row.append((*rgb, alpha // len(hits)))
        rows.append(row)
    return rows

def png(rows):
    chunk = lambda t, d: struct.pack(">I", len(d)) + t + d + struct.pack(">I", zlib.crc32(t + d))
    raw = b"".join(b"\0" + bytes(v for p in row for v in p) for row in rows)
    head = struct.pack(">IIBBBBB", len(rows), len(rows), 8, 6, 0, 0, 0)
    return b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", head) + chunk(b"IDAT", zlib.compress(raw, 9)) + chunk(b"IEND", b"")

def bmp(rows):
    n = len(rows)
    head = struct.pack("<IiiHHIIiiII", 40, n, n * 2, 1, 32, 0, 0, 0, 0, 0, 0)
    body = b"".join(bytes((b, g, r, a)) for row in reversed(rows) for r, g, b, a in row)
    return head + body + bytes(((n + 31) // 32 * 4) * n)

big = png(pixels(256, 4))
images = [(n, bmp(pixels(n))) for n in (16, 24, 32, 48)] + [(0, big)]
offset, table = 6 + 16 * len(images), b""
for n, data in images:
    table += struct.pack("<BBBBHHII", n, n, 0, 0, 1, 32, len(data), offset)
    offset += len(data)
open("icon.png", "wb").write(big)
open("icon.ico", "wb").write(struct.pack("<HHH", 0, 1, len(images)) + table + b"".join(d for _, d in images))
