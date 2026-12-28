#!/usr/bin/env python3
"""tools/hosttest/data/woff: aynı küçük yazı tipinin TTF, WOFF ve WOFF2 halleri.

fontTools ve brotli modüllerini ister. Kaynak: DejaVu Sans (lisansı aynı klasörde).
"""
import os
from fontTools import subset
from fontTools.ttLib import TTFont, woff2

here = os.path.dirname(os.path.abspath(__file__))
src = os.path.join(here, "../base/usr/share/fonts/DejaVuSans.ttf")
out = os.path.join(here, "hosttest/data/woff")
os.makedirs(out, exist_ok=True)

opt = subset.Options()
opt.layout_features = ["*"]
opt.notdef_outline = True
font = subset.load_font(src, opt)
s = subset.Subsetter(opt)
s.populate(text="AVTo.fiflçğİşé 0189▲")
s.subset(font)
plain = os.path.join(out, "kucuk.ttf")
font.save(plain)

f = TTFont(plain)
f.flavor = "woff"
f.save(os.path.join(out, "kucuk.woff"))
for name, tables in [("kucuk", None), ("hmtx", {"glyf", "loca", "hmtx"}), ("duz", set())]:
    f = TTFont(plain)
    f.flavor = "woff2"
    f.flavorData = woff2.WOFF2FlavorData(transformedTables=tables) if tables is not None else None
    f.save(os.path.join(out, name + ".woff2"))
