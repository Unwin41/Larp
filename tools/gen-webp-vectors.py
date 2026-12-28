#!/usr/bin/env python3
"""tools/hosttest/data/webp: WebP ve hareketli GIF örnekleri,
Pillow'un (libwebp) çözdüğü RGBA pikseller.

Kullanım: gen-webp-vectors.py [klasör [adet]] — adet verilirse rastgele
boyut ve ayarlarla o kadar büyük örnek üretir (elle denemek için).
"""
import io, math, os, random, sys
from PIL import Image

out = sys.argv[1] if len(sys.argv) > 1 else os.path.join(os.path.dirname(os.path.abspath(__file__)), "hosttest/data/webp")
os.makedirs(out, exist_ok=True)


def picture(w, h, alpha=False, seed=1):
    r = random.Random(seed)
    k = [r.uniform(3, 25) for _ in range(6)]
    im = Image.new("RGBA", (w, h))
    px = im.load()
    for y in range(h):
        for x in range(w):
            c = [int(127 + 120 * math.sin(x / k[i] + y / k[i + 3])) for i in range(3)]
            if (x // 9 + y // 7) % 5 == 0:
                c = [250, 30 * (x // 9) % 256, 40]
            if (x * 7 + y * 3) % 31 == 0:
                c = [r.randrange(256) for _ in c]
            a = 255
            if alpha:
                a = max(0, min(255, int(300 - 6 * abs(x - w / 2) - 4 * abs(y - h / 2))))
            px[x, y] = (*c, a)
    return im


def save(name, frames, kind="WEBP", **kw):
    b = io.BytesIO()
    first, *rest = frames
    if rest:
        kw.update(save_all=True, append_images=rest)
    first.save(b, kind, **kw)
    data = b.getvalue()
    im = Image.open(io.BytesIO(data))
    raw = b""
    for i in range(getattr(im, "n_frames", 1)):
        im.seek(i)
        raw += im.convert("RGBA").tobytes()
    base = os.path.join(out, f"{name}-{im.width}x{im.height}")
    open(f"{base}.{kind.lower()}", "wb").write(data)
    open(base + ".rgba", "wb").write(raw)


if len(sys.argv) > 2:
    for i in range(int(sys.argv[2])):
        r = random.Random(i)
        a = r.random() < 0.4
        im = picture(r.randrange(1, 300), r.randrange(1, 300), a, i)
        if r.random() < 0.3:
            im = im.quantize(r.choice([2, 3, 4, 9, 16, 60, 256])).convert("RGBA")
        if not a:
            im = im.convert("RGB")
        save(f"r{i}", [im], lossless=r.random() < 0.4, quality=r.randrange(101), method=r.randrange(7), exact=r.random() < 0.5, alpha_quality=r.choice([100, 100, 60, 10]))
    sys.exit()

rgb, rgba = picture(41, 35).convert("RGB"), picture(33, 38, True)
save("q75", [rgb], quality=75)
save("q5", [rgb], quality=5, method=6)
save("q100", [rgb], quality=100)
save("tek", [picture(1, 1).convert("RGB")], quality=80)
save("alfa", [rgba], quality=70)
save("alfa-kaba", [rgba], quality=70, alpha_quality=20)
save("kayipsiz", [rgb], lossless=True)
save("kayipsiz-alfa", [rgba], lossless=True, quality=100, method=6, exact=True)
save("kayipsiz-hizli", [rgb], lossless=True, quality=0, method=0)
for n in (2, 4, 13, 90):
    save(f"palet{n}", [rgb.quantize(n).convert("RGB")], lossless=True)
walk = []
for i in range(4):
    f = Image.new("RGBA", (30, 24), (0, 0, 0, 0))
    f.paste(picture(12, 10, seed=5), (i * 5, i * 3))
    walk.append(f)
save("oynar", walk, lossless=True, duration=[40, 80, 120, 160], loop=3)
save("oynar-kayipli", walk, quality=60, duration=100, minimize_size=True)
for d in (1, 2, 3):
    save(f"gif{d}", walk, "GIF", duration=[40, 80, 120, 160], loop=2, disposal=d)
save("gif-opak", [picture(30, 24, seed=i).convert("RGB") for i in range(3)], "GIF", duration=50)
