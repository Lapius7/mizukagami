"""`receiver.exe --gallery <dir> --icon` が書き出した絵を .ico にまとめる。引数: 入力フォルダ 出力"""
import struct, sys, zlib, pathlib

src, out = pathlib.Path(sys.argv[1]), sys.argv[2]
def chunk(k, d): return struct.pack(">I", len(d)) + k + d + struct.pack(">I", zlib.crc32(k + d))
items = []
for n in (16, 20, 24, 32, 40, 48, 64, 128, 256):
    b = (src / f"{n}.bgra").read_bytes()
    px = bytearray()
    for i in range(0, n * n * 4, 4):
        c, a = b[i:i + 3], b[i + 3]
        # 乗算済みの色を戻す
        px += bytes(min(255, v * 255 // a) if a else 0 for v in c) + bytes([a])
    if n >= 64:
        rows = b"".join(b"\0" + b"".join(bytes((px[p + 2], px[p + 1], px[p], px[p + 3])) for p in range(y * n * 4, (y + 1) * n * 4, 4)) for y in range(n))
        d = b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", n, n, 8, 6, 0, 0, 0)) + chunk(b"IDAT", zlib.compress(rows, 9)) + chunk(b"IEND", b"")
    else:
        rows = b"".join(bytes(px[y * n * 4:(y + 1) * n * 4]) for y in reversed(range(n)))
        d = struct.pack("<IiiHHIIiiII", 40, n, n * 2, 1, 32, 0, len(rows), 0, 0, 0, 0) + rows + bytes(((n + 31) // 32 * 4) * n)
    items.append((n, d))
off = 6 + 16 * len(items)
head = struct.pack("<HHH", 0, 1, len(items))
for n, d in items:
    head += struct.pack("<BBBBHHII", n % 256, n % 256, 0, 0, 1, 32, len(d), off)
    off += len(d)
open(out, "wb").write(head + b"".join(d for _, d in items))
