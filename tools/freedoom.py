#!/usr/bin/env python3
"""Freedoom arşivinden oyun dosyalarını çıkarır.

    tools/freedoom.py freedoom-X.zip HEDEF

WAD'lar aynı adla ama gzip'li yazılır (57 MB → 23 MB): Larp'taki DOOM ilk
baytlara bakıp kendisi açar. Çıktı her derlemede aynıdır (zaman damgası yok).
"""

import gzip
import pathlib
import sys
import zipfile

NOTE = """Bu dizindeki .wad dosyaları yer kazanmak için gzip ile sıkıştırılmıştır.
Larp'taki DOOM ikisini de açar. Başka bir programda kullanmak için:

    gzip -dc freedoom1.wad > /tmp/freedoom1.wad

İçerik: Freedoom (https://freedoom.github.io), lisansı COPYING.txt'te.
Program: Crispy Doom, GPL-2 (DOOM-LISANS).
"""


def main() -> None:
    archive, out = zipfile.ZipFile(sys.argv[1]), pathlib.Path(sys.argv[2])
    for name in archive.namelist():
        base = name.rsplit("/", 1)[-1]
        if base in ("freedoom1.wad", "freedoom2.wad"):
            (out / base).write_bytes(gzip.compress(archive.read(name), 9, mtime=0))
        elif base in ("COPYING.txt", "CREDITS.txt", "CREDITS-MUSIC.txt"):
            (out / base).write_bytes(archive.read(name))
    (out / "OKUBENI.txt").write_text(NOTE, encoding="utf-8")


main()
