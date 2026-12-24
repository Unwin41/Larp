#!/usr/bin/env python3
"""tools/hosttest/data/images/ altına resim örnekleri ve beklenen RGBA çıktılarını üretir.

Her örnek için AD.(png|jpg|bmp) ve Pillow'un çözdüğü AD.rgba (genişlik ve yükseklik
dosya adında: AD-GxY). PNG'nin aralamalı ve 16 bit türleri Pillow yazamadığı için
buradaki küçük kodlayıcıyla yazılır. Yeniden üretmek için:
python3 tools/gen-image-vectors.py
"""
import io, os, random, struct, zlib
from PIL import Image, ImageDraw

out_dir = os.path.join(os.path.dirname(os.path.abspath(__file__)), "hosttest", "data", "images")
os.makedirs(out_dir, exist_ok=True)
for f in os.listdir(out_dir):
    os.remove(os.path.join(out_dir, f))
rnd = random.Random(7)


def picture(w, h, alpha=False):
    im = Image.new("RGBA", (w, h))
    px = im.load()
    for y in range(h):
        for x in range(w):
            px[x, y] = (x * 255 // max(1, w - 1), y * 255 // max(1, h - 1), (x * y) % 256,
                        (x * 7 + y * 3) % 256 if alpha else 255)
    d = ImageDraw.Draw(im)
    d.ellipse((w // 5, h // 5, w * 3 // 4, h * 4 // 5), fill=(240, 200, 40, 200 if alpha else 255))
    d.rectangle((w // 2, 2, w - 3, h // 3), fill=(20, 60, 200, 255))
    return im


def save(name, data, ref):
    rgba = ref.convert("RGBA")
    base = f"{name}-{rgba.width}x{rgba.height}"
    ext = {b"\x89P": "png", b"\xff\xd8": "jpg", b"BM": "bmp"}[data[:2]]
    with open(os.path.join(out_dir, f"{base}.{ext}"), "wb") as f:
        f.write(data)
    with open(os.path.join(out_dir, f"{base}.rgba"), "wb") as f:
        f.write(rgba.tobytes())


def pil(im, fmt, **kw):
    b = io.BytesIO()
    im.save(b, fmt, **kw)
    data = b.getvalue()
    return data, Image.open(io.BytesIO(data))


def png_raw(w, h, color, depth, rows, interlace, extra=b""):
    """rows(x, y) → örnek listesi; süzgeçler rastgele seçilir."""
    ch = {0: 1, 2: 3, 3: 1, 4: 2, 6: 4}[color]

    def pack(samples):
        if depth == 16:
            return b"".join(struct.pack(">H", s) for s in samples)
        if depth == 8:
            return bytes(samples)
        bits, n, out = 0, 0, bytearray()
        for s in samples:
            bits = bits << depth | s
            n += depth
            if n == 8:
                out.append(bits); bits = n = 0
        if n:
            out.append(bits << (8 - n))
        return bytes(out)

    bpp = max(1, ch * depth // 8)

    def filt(lines):
        out, prev = bytearray(), None
        for line in lines:
            ft = rnd.randrange(5)
            prev = prev or bytes(len(line))
            res = bytearray()
            for i, v in enumerate(line):
                a = line[i - bpp] if i >= bpp else 0
                b = prev[i]
                c = prev[i - bpp] if i >= bpp else 0
                if ft == 0: p = 0
                elif ft == 1: p = a
                elif ft == 2: p = b
                elif ft == 3: p = (a + b) // 2
                else:
                    pp = a + b - c; pa, pb, pc = abs(pp - a), abs(pp - b), abs(pp - c)
                    p = a if pa <= pb and pa <= pc else (b if pb <= pc else c)
                res.append((v - p) & 255)
            out.append(ft); out += res
            prev = line
        return bytes(out)

    if interlace:
        raw = b""
        for x0, y0, dx, dy in [(0, 0, 8, 8), (4, 0, 8, 8), (0, 4, 4, 8), (2, 0, 4, 4), (0, 2, 2, 4), (1, 0, 2, 2), (0, 1, 1, 2)]:
            xs = list(range(x0, w, dx)); ys = list(range(y0, h, dy))
            if xs and ys:
                raw += filt([pack([s for x in xs for s in rows(x, y)]) for y in ys])
    else:
        raw = filt([pack([s for x in range(w) for s in rows(x, y)]) for y in range(h)])

    def chunk(t, b):
        return struct.pack(">I", len(b)) + t + b + struct.pack(">I", zlib.crc32(t + b))
    ihdr = struct.pack(">IIBBBBB", w, h, depth, color, 0, 0, 1 if interlace else 0)
    data = b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", ihdr) + extra + chunk(b"IDAT", zlib.compress(raw)) + chunk(b"IEND", b"")
    return data, Image.open(io.BytesIO(data))


pic = picture(37, 23)
pica = picture(29, 31, alpha=True)
# PNG: Pillow ile
for name, im in [("png-rgb", pic.convert("RGB")), ("png-rgba", pica), ("png-l", pic.convert("L")),
                 ("png-la", pica.convert("LA")), ("png-1", pic.convert("1")),
                 ("png-p", pic.convert("P", palette=Image.ADAPTIVE, colors=40))]:
    save(name, *pil(im, "PNG"))
p = pica.convert("P", palette=Image.ADAPTIVE, colors=16)
save("png-ptrns", *pil(p, "PNG", transparency=3))
# PNG: kendi kodlayıcımızla (16 bit, düşük bit derinlikli gri, aralama, tRNS anahtar rengi)
W, H = 19, 13
save("png-rgb16-adam7", *png_raw(W, H, 2, 16, lambda x, y: [x * 3000, y * 5000, (x * y * 977) % 65536], True))
save("png-rgba16", *png_raw(W, H, 6, 16, lambda x, y: [x * 3000, y * 5000, 4000, (x + y) * 2000], False))
save("png-g2-adam7", *png_raw(W, H, 0, 2, lambda x, y: [(x + y) % 4], True))
save("png-g4", *png_raw(W, H, 0, 4, lambda x, y: [(x * y) % 16], False))
g16, _ = png_raw(W, H, 0, 16, lambda x, y: [(x % 3) * 30000], False,
                extra=struct.pack(">I", 2) + b"tRNS" + struct.pack(">H", 30000) +
                struct.pack(">I", zlib.crc32(b"tRNS" + struct.pack(">H", 30000))))
# Pillow 16 bit griyi 8 bite kırpar ve tRNS'yi uygulamaz: beklenen elle (üst bayt, anahtar renk saydam)
ref = Image.new("RGBA", (W, H))
for y in range(H):
    for x in range(W):
        v = (x % 3) * 30000
        ref.putpixel((x, y), (v >> 8, v >> 8, v >> 8, 0 if v == 30000 else 255))
save("png-g16-trns", g16, ref)
save("png-rgba8-adam7", *png_raw(W, H, 6, 8, lambda x, y: [x * 13, y * 19, 100, 255 - x * 5], True))
pal = bytes([0, 0, 0, 255, 0, 0, 0, 255, 0, 0, 0, 255])
save("png-p2-adam7", *png_raw(W, H, 3, 2, lambda x, y: [(x + 2 * y) % 4], True,
                              extra=struct.pack(">I", 12) + b"PLTE" + pal + struct.pack(">I", zlib.crc32(b"PLTE" + pal))))
# JPEG
big = picture(67, 45)
for name, kw in [("jpg-444", dict(subsampling=0)), ("jpg-422", dict(subsampling=1)), ("jpg-420", dict(subsampling=2)),
                 ("jpg-prog", dict(progressive=True, subsampling=2)), ("jpg-prog444", dict(progressive=True, subsampling=0)),
                 ("jpg-q30", dict(quality=30)), ("jpg-q100", dict(quality=100, subsampling=0)),
                 ("jpg-opt", dict(optimize=True)), ("jpg-rst", dict(restart_marker_blocks=3))]:
    save(name, *pil(big.convert("RGB"), "JPEG", quality=kw.pop("quality", 90), **kw))
save("jpg-gray", *pil(big.convert("L"), "JPEG", quality=85))
save("jpg-gray-prog", *pil(big.convert("L"), "JPEG", quality=85, progressive=True))
save("jpg-cmyk", *pil(big.convert("CMYK"), "JPEG", quality=90))
# BMP
for name, im in [("bmp-24", pic.convert("RGB")), ("bmp-32", pica), ("bmp-8", pic.convert("L")),
                 ("bmp-1", pic.convert("1")), ("bmp-p", pic.convert("P", palette=Image.ADAPTIVE, colors=16))]:
    save(name, *pil(im, "BMP"))
# 16 bit RGB565 BITFIELDS (Pillow yazamaz): elle
w, h = 9, 5
rows = []
for y in range(h):
    row = b"".join(struct.pack("<H", ((x * 3) << 11) | ((y * 12) << 5) | (x + y)) for x in range(w))
    rows.append(row + b"\0" * ((-len(row)) % 4))
pixels = b"".join(reversed(rows))
hdr = struct.pack("<IiiHHIIiiII", 40, w, h, 1, 16, 3, len(pixels), 2835, 2835, 0, 0) + struct.pack("<III", 0xf800, 0x07e0, 0x001f)
data = b"BM" + struct.pack("<IHHI", 14 + len(hdr) + len(pixels), 0, 0, 14 + len(hdr)) + hdr + pixels
save("bmp-565", data, Image.open(io.BytesIO(data)))
print(out_dir, len(os.listdir(out_dir)), "dosya")
