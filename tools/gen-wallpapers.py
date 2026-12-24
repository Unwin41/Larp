#!/usr/bin/env python3
"""base/usr/share/duvar/ altındaki duvar kâğıtlarını üretir (Larp'ın kendi çizimleri).

Sakin, grafit ağırlıklı soyut görüntüler; tek vurgu rengi (#7aa2f7 ailesi).
Yeniden üretmek için: python3 tools/gen-wallpapers.py
"""
import os
import numpy as np
from PIL import Image, ImageFilter

W, H = 1920, 1200
out = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "base", "usr", "share", "duvar")
os.makedirs(out, exist_ok=True)
rng = np.random.default_rng(41)
yy, xx = np.mgrid[0:H, 0:W].astype(np.float32)


def lerp(a, b, t):
    a, b = np.array(a, np.float32), np.array(b, np.float32)
    return a + (b - a) * t[..., None]


def finish(img, name, grain=2.0):
    img = img + rng.normal(0, grain, img.shape)  # bantlanmayı kıran ince gren
    Image.fromarray(np.clip(img, 0, 255).astype(np.uint8)).save(os.path.join(out, name), quality=88, optimize=True, progressive=True)


# 1) Sis: üst üste binen yumuşak tepeler, yukarı doğru açılan mavi-grafit sis
sky = lerp((40, 46, 58), (18, 20, 26), np.clip(yy / H, 0, 1))
img = sky.copy()
layers = [(0.50, (34, 40, 52), 70, 0.0021), (0.60, (28, 33, 43), 90, 0.0016), (0.70, (22, 26, 34), 60, 0.0027),
          (0.80, (17, 20, 26), 80, 0.0012)]
for base, col, amp, f in layers:
    ph = rng.uniform(0, 6.28, 3)
    ridge = H * base + amp * (np.sin(xx[0] * f + ph[0]) + 0.5 * np.sin(xx[0] * f * 2.3 + ph[1]) + 0.25 * np.sin(xx[0] * f * 5.1 + ph[2]))
    mask = (yy > ridge[None, :]).astype(np.float32)
    mask = np.array(Image.fromarray((mask * 255).astype(np.uint8)).filter(ImageFilter.GaussianBlur(2)), np.float32) / 255
    img = img * (1 - mask[..., None]) + np.array(col, np.float32) * mask[..., None]
    # Tepenin üstünde sis
    fog = np.exp(-np.maximum(0, ridge[None, :] - yy) / 60.0) * (yy < ridge[None, :])
    img += fog[..., None] * np.array([10, 13, 18], np.float32)
finish(img, "sis.jpg")

# 2) Kıyı: ufuk çizgisi, sakin su yansıması, tek ince mavi ışık
t = np.clip(yy / (H * 0.58), 0, 1)
img = lerp((30, 34, 44), (52, 60, 76), t)
water = yy > H * 0.58
wt = np.clip((yy - H * 0.58) / (H * 0.42), 0, 1)
img[water] = lerp((40, 46, 58), (16, 18, 23), wt)[water]
glow = np.exp(-((xx - W * 0.68) / 260) ** 2 - ((yy - H * 0.58) / 22) ** 2)
img += glow[..., None] * np.array([60, 90, 140], np.float32)
seg = np.array(Image.fromarray((rng.random((H // 6 + 1, W // 40 + 1)) * 255).astype(np.uint8)).resize((W, H // 6 + 1), Image.BILINEAR), np.float32)[(yy // 6).astype(int), xx.astype(int)] / 255
lines = water & (yy.astype(int) % 6 == 0) & (seg > 0.62) & (np.abs(xx - W * 0.68) < 200 + (yy - H * 0.58) * 2.2)
img[lines] += np.array([14, 18, 26], np.float32) * (1 - wt[lines])[..., None]
finish(img, "kiyi.jpg")

# 3) Gece: koyu düzlem, büyük ince yay ve dağınık soluk noktalar
img = lerp((20, 22, 29), (11, 12, 16), np.clip((xx + yy) / (W + H), 0, 1))
r = np.hypot(xx - W * 0.82, yy - H * 1.05)
for rad, a in [(900, 1.0), (1040, 0.45), (1180, 0.2)]:
    ring = np.exp(-((r - rad) / 1.6) ** 2) * a
    img += ring[..., None] * np.array([90, 125, 190], np.float32)
halo = np.exp(-((r - 900) / 120) ** 2) * (r < 900)
img += halo[..., None] * np.array([8, 12, 20], np.float32)
stars = rng.random((H, W)) > 0.99935
img[stars] += rng.uniform(25, 70, (stars.sum(), 1)).astype(np.float32)
finish(img, "gece.jpg", grain=1.5)
for f in sorted(os.listdir(out)):
    print(f, os.path.getsize(os.path.join(out, f)) // 1024, "KiB")
