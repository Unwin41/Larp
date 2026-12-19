#!/usr/bin/env python3
"""tools/hosttest/data/font_vectors.txt: gliflerin
kutusu, fontTools ile hesaplanan tam alanı (mürekkep) ve ilerlemesi;
liblarp::gui::ttf bunlarla karşılaştırılır.
Satır: KARAKTER_KODU GENİŞLİK YÜKSEKLİK MÜREKKEP İLERLEME (32 px; kutu ve alan fontTools'tan).
Mürekkep: kontur alanı × ölçek² × 255 (ipucusuz, kenar yumuşatmalı çizimin toplamı)."""
import math, os
from fontTools.ttLib import TTFont
from fontTools.pens.areaPen import AreaPen

path = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "base", "usr", "share", "fonts", "DejaVuSans.ttf")
tt = TTFont(path)
cmap = tt.getBestCmap()
hmtx = tt["hmtx"]
out = []
for ch in "AaBgQ@&%İıŞşĞğÜüÖöÇç€→1/x":
    # Kutu: fontTools sınırlarından (ölçeklenmiş, tam piksellere yuvarlanmış)
    from fontTools.pens.boundsPen import BoundsPen
    bp = BoundsPen(tt.getGlyphSet())
    tt.getGlyphSet()[cmap[ord(ch)]].draw(bp)
    sc = 32 / tt["head"].unitsPerEm
    x0, y0, x1, y1 = bp.bounds
    w, h = math.ceil(x1 * sc) - math.floor(x0 * sc), math.ceil(y1 * sc) - math.floor(y0 * sc)
    pen = AreaPen(tt.getGlyphSet())
    tt.getGlyphSet()[cmap[ord(ch)]].draw(pen)
    ink = int(abs(pen.value) * (32 / tt["head"].unitsPerEm) ** 2 * 255)
    adv = hmtx[cmap[ord(ch)]][0]
    out.append(f"{ord(ch)} {w} {h} {ink} {adv}")
dst = os.path.join(os.path.dirname(os.path.abspath(__file__)), "hosttest", "data", "font_vectors.txt")
open(dst, "w").write("\n".join(out) + "\n")
print(dst, len(out))
