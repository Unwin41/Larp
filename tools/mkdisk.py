#!/usr/bin/env python3
"""Larp için test diski oluşturur: MBR bölüm tablosu + FAT32 bölümü.

Dış araç gerektirmez. Kullanım: mkdisk.py <çıktı.img> [boyut_MiB]
"""
import struct, sys, time

out = sys.argv[1]
size_mib = int(sys.argv[2]) if len(sys.argv) > 2 else 256
SECTOR = 512
total = size_mib * 1024 * 1024 // SECTOR
part_start = 2048
part_sectors = total - part_start

spc = 4                 # 2 KiB küme
reserved = 32
nfats = 2
# FAT boyutunu yinelemeli hesapla
fat_sectors = 1
while True:
    data = part_sectors - reserved - nfats * fat_sectors
    clusters = data // spc
    need = (clusters + 2) * 4 // SECTOR + 1
    if need <= fat_sectors:
        break
    fat_sectors = need
assert clusters >= 65525, "FAT32 için disk çok küçük"

img = open(out, "wb")
img.truncate(total * SECTOR)

def write(sector, data):
    img.seek(sector * SECTOR)
    img.write(data)

# MBR
mbr = bytearray(512)
# Önyüklenebilir değil: BIOS'a "sonraki aygıtı dene" de (int 18h).
mbr[0:5] = b"\xCD\x18\xF4\xEB\xFD"
mbr[446:462] = struct.pack("<B3sB3sII", 0, b"\x00\x02\x00", 0x0C, b"\xfe\xff\xff", part_start, part_sectors)
mbr[510:512] = b"\x55\xaa"
write(0, mbr)

# Önyükleme sektörü
bs = bytearray(512)
bs[0:3] = b"\xEB\x58\x90"
bs[3:11] = b"LARP    "
struct.pack_into("<HBHBHHBHHHII", bs, 11, SECTOR, spc, reserved, nfats, 0, 0, 0xF8, 0, 32, 64, part_start, part_sectors)
struct.pack_into("<IHHIHH", bs, 36, fat_sectors, 0, 0, 2, 1, 6)
bs[64] = 0x80
bs[66] = 0x29
struct.pack_into("<I", bs, 67, int(time.time()) & 0xFFFFFFFF)
bs[71:82] = b"LARPDISK   "
bs[82:90] = b"FAT32   "
bs[510:512] = b"\x55\xaa"

fsinfo = bytearray(512)
struct.pack_into("<I", fsinfo, 0, 0x41615252)
struct.pack_into("<IIII", fsinfo, 484, 0x61417272, clusters - 2, 4, 0)
struct.pack_into("<I", fsinfo, 508, 0xAA550000)

for base in (0, 6):
    write(part_start + base, bs)
    write(part_start + base + 1, fsinfo)

# Kök dizin (küme 2) ve BENIOKU.TXT (küme 3)
text = "Bu disk Larp'ın test diskidir (FAT32).\n".encode()
fat = bytearray(SECTOR)
struct.pack_into("<IIII", fat, 0, 0x0FFFFFF8, 0x0FFFFFFF, 0x0FFFFFFF, 0x0FFFFFFF)
for i in range(nfats):
    write(part_start + reserved + i * fat_sectors, fat)

t = time.localtime()
fdate = ((t.tm_year - 1980) << 9) | (t.tm_mon << 5) | t.tm_mday
ftime = (t.tm_hour << 11) | (t.tm_min << 5) | (t.tm_sec // 2)
root = bytearray(spc * SECTOR)
root[0:11] = b"LARPDISK   "
root[11] = 0x08
ent = bytearray(32)
ent[0:11] = b"BENIOKU TXT"
ent[11] = 0x20
struct.pack_into("<HHHHHHHI", ent, 14, ftime, fdate, fdate, 0, ftime, fdate, 3, len(text))
root[32:64] = ent
data_start = part_start + reserved + nfats * fat_sectors
write(data_start, root)
write(data_start + spc, text)
img.close()
print(f"→ {out}: {size_mib} MiB, FAT32, {clusters} küme × {spc * SECTOR} B")
