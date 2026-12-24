#!/usr/bin/env python3
"""userspace/liblarp/src/web/entities.txt dosyasını üretir (HTML adlı karakterleri).

Kaynak: Python'un html.entities.html5 tablosu (WHATWG listesi). Her satır
`ad=KOD[,KOD]` biçimindedir; satırlar bayt sırasındadır (ikili arama için).
Noktalı virgülsüz yazılabilen eski adlar `;` olmadan ayrıca yer alır.
"""
import html.entities, os

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
rows = sorted((k.encode(), v) for k, v in html.entities.html5.items())
with open(os.path.join(ROOT, "userspace/liblarp/src/web/entities.txt"), "wb") as f:
    for k, v in rows:
        f.write(k + b"=" + ",".join(f"{ord(c):x}" for c in v).encode() + b"\n")
