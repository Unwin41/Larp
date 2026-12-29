#!/usr/bin/env python3
"""tools/hosttest/data/pdf/ altına örnek PDF'ler ve poppler'ın çizdiği sayfaları üretir.

  belge.pdf       metin (gömülü ve gömülmemiş yazı tipleri), içindekiler, bağlantılar,
                  desen, renk geçişi, saydamlık, karışım kipi, kırpma
  resimler.pdf    JPEG, JPEG 2000, CCITT G4, JBIG2, saydamlık maskesi, dizinli renk
  parola-*.pdf    belge.pdf'in şifrelenmiş hâlleri (kullanıcı parolası: larp)
  AD-N.png        beklenen görünüm (72 dpi)

Gerekenler: reportlab, pypdf, cryptography, Pillow, poppler-utils. Yeniden üretmek için:
python3 tools/gen-pdf-vectors.py
"""
import glob, io, math, os, struct, subprocess, zlib
from PIL import Image, ImageDraw, TiffImagePlugin
from pypdf import PdfReader, PdfWriter
from reportlab import rl_config
from reportlab.lib.colors import Color, HexColor
from reportlab.pdfbase import pdfmetrics
from reportlab.pdfbase.ttfonts import TTFont
from reportlab.pdfgen import canvas

rl_config.invariant = 1
here = os.path.dirname(os.path.abspath(__file__))
out = os.path.join(here, "hosttest", "data", "pdf")
fonts = os.path.join(here, "..", "base", "usr", "share", "fonts")
os.makedirs(out, exist_ok=True)
for f in glob.glob(os.path.join(out, "*")):
    os.remove(f)
W, H = 420, 300


def belge():
    for n in ("InstrumentSans-Regular", "InstrumentSans-Bold", "LiberationSerif-Regular"):
        pdfmetrics.registerFont(TTFont(n, os.path.join(fonts, n + ".ttf")))
    c = canvas.Canvas(os.path.join(out, "belge.pdf"), pagesize=(W, H), pageCompression=1)
    c.setTitle("Larp örnek belgesi")
    c.setAuthor("Larp")
    # 1: metin ve bağlantılar
    c.bookmarkPage("s1")
    c.addOutlineEntry("Giriş", "s1", 0)
    c.setFont("InstrumentSans-Bold", 24)
    c.drawString(30, 250, "Şırıl şırıl İğde ağacı")
    c.setFont("LiberationSerif-Regular", 12)
    for i, t in enumerate(["Bu belge Larp'ın PDF okuyucusunu denemek için üretildi. Uzun bir satır",
                           "ikiye bölünür; aranan sözcük satır sonunda bile bu-",
                           "lunabilmelidir."]):
        c.drawString(30, 215 - i * 16, t)
    c.setFont("Helvetica", 12)
    c.drawString(30, 150, "Helvetica: The quick brown fox (1234)")
    c.setFont("Courier-Bold", 12)
    c.drawString(30, 130, "Courier: fn main() {}")
    c.setFont("Times-Italic", 12)
    c.drawString(30, 110, "Times: jumps over the lazy dog")
    c.setFillColor(HexColor("#1a5fb4"))
    c.setFont("InstrumentSans-Regular", 13)
    c.drawString(30, 70, "Larp'ın sayfası")
    c.linkURL("https://github.com/Unwin41/Larp", (30, 66, 130, 84), relative=0)
    c.drawString(180, 70, "Son sayfaya git")
    c.linkRect("", "s3", (180, 66, 280, 84), relative=0, Border="[0 0 0]")
    c.showPage()
    # 2: çizimler
    c.bookmarkPage("s2")
    c.addOutlineEntry("Çizimler", "s2", 0)
    c.linearGradient(20, 200, 200, 280, (HexColor("#ff8c1a"), HexColor("#3d63c4")), extend=False)
    c.saveState()
    p = c.beginPath()
    p.circle(300, 230, 50)
    c.clipPath(p, stroke=0)
    c.radialGradient(300, 230, 50, (HexColor("#ffffff"), HexColor("#7a1f1a")))
    c.restoreState()
    for i, col in enumerate(("#e5484d", "#30a46c", "#3e63dd")):
        c.setFillColor(HexColor(col))
        c.setFillAlpha(0.55)
        c.circle(70 + i * 35, 130, 35, stroke=0, fill=1)
    c.setFillAlpha(1)
    c.setLineWidth(5)
    c.setLineJoin(1)
    c.setLineCap(1)
    c.setDash(12, 9)
    p = c.beginPath()
    p.moveTo(220, 100)
    p.curveTo(260, 190, 330, 20, 390, 150)
    c.drawPath(p)
    c.setDash()
    c.setLineWidth(0.5)
    for i in range(12):
        a = i * math.pi / 6
        c.line(80, 45, 80 + 30 * math.cos(a), 45 + 30 * math.sin(a))
    c.saveState()
    c.translate(200, 30)
    c.rotate(15)
    c.setFillColor(Color(0, 0, 0))
    c.setFont("InstrumentSans-Bold", 20)
    c.drawString(0, 0, "Eğik yazı")
    c.restoreState()
    c.showPage()
    # 3: döndürülmüş sayfa, alt başlık
    c.setPageRotation(90)
    c.bookmarkPage("s3")
    c.addOutlineEntry("Yan sayfa", "s3", 1)
    c.setFont("InstrumentSans-Regular", 18)
    c.drawString(40, 200, "Bu sayfa yan duruyor: ğüşıöç")
    c.rect(40, 60, 200, 90)
    c.showPage()
    c.save()


# ─────────────── MQ kodlayıcı ve JBIG2 (genel bölge) ───────────────

QE = [(0x5601, 1, 1, 1), (0x3401, 2, 6, 0), (0x1801, 3, 9, 0), (0x0AC1, 4, 12, 0), (0x0521, 5, 29, 0), (0x0221, 38, 33, 0),
      (0x5601, 7, 6, 1), (0x5401, 8, 14, 0), (0x4801, 9, 14, 0), (0x3801, 10, 14, 0), (0x3001, 11, 17, 0), (0x2401, 12, 18, 0),
      (0x1C01, 13, 20, 0), (0x1601, 29, 21, 0), (0x5601, 15, 14, 1), (0x5401, 16, 14, 0), (0x5101, 17, 15, 0), (0x4801, 18, 16, 0),
      (0x3801, 19, 17, 0), (0x3401, 20, 18, 0), (0x3001, 21, 19, 0), (0x2801, 22, 19, 0), (0x2401, 23, 20, 0), (0x2201, 24, 21, 0),
      (0x1C01, 25, 22, 0), (0x1801, 26, 23, 0), (0x1601, 27, 24, 0), (0x1401, 28, 25, 0), (0x1201, 29, 26, 0), (0x1101, 30, 27, 0),
      (0x0AC1, 31, 28, 0), (0x09C1, 32, 29, 0), (0x08A1, 33, 30, 0), (0x0521, 34, 31, 0), (0x0441, 35, 32, 0), (0x02A1, 36, 33, 0),
      (0x0221, 37, 34, 0), (0x0141, 38, 35, 0), (0x0111, 39, 36, 0), (0x0085, 40, 37, 0), (0x0049, 41, 38, 0), (0x0025, 42, 39, 0),
      (0x0015, 43, 40, 0), (0x0009, 44, 41, 0), (0x0005, 45, 42, 0), (0x0001, 45, 43, 0), (0x5601, 46, 46, 0)]


class Mq:
    """T.88 Ek E'deki kodlayıcı"""

    def __init__(self):
        self.a, self.c, self.ct, self.out, self.cx = 0x8000, 0, 12, bytearray([0]), {}

    def byte(self):
        if self.out[-1] == 0xFF:
            self.out.append(self.c >> 20 & 0xFF)
            self.c &= 0xFFFFF
            self.ct = 7
            return
        if self.c >= 0x8000000:
            self.out[-1] += 1
            self.c &= 0x7FFFFFF
            if self.out[-1] == 0xFF:
                self.out.append(self.c >> 20 & 0xFF)
                self.c &= 0xFFFFF
                self.ct = 7
                return
        self.out.append(self.c >> 19 & 0xFF)
        self.c &= 0x7FFFF
        self.ct = 8

    def renorm(self):
        while True:
            self.a = self.a << 1 & 0xFFFF
            self.c <<= 1
            self.ct -= 1
            if self.ct == 0:
                self.byte()
            if self.a & 0x8000:
                return

    def put(self, ctx, bit):
        i, mps = self.cx.get(ctx, (0, 0))
        qe, nm, nl, sw = QE[i]
        self.a -= qe
        if bit == mps:
            if self.a & 0x8000:
                self.c += qe
                return
            if self.a < qe:
                self.a = qe
            else:
                self.c += qe
            self.cx[ctx] = (nm, mps)
        else:
            if self.a < qe:
                self.c += qe
            else:
                self.a = qe
            self.cx[ctx] = (nl, mps ^ sw)
        self.renorm()

    def done(self):
        t = self.c + self.a
        self.c |= 0xFFFF
        if self.c >= t:
            self.c -= 0x8000
        for _ in range(2):
            self.c <<= self.ct
            self.byte()
        return bytes(self.out[1:]).rstrip(b"\xff") + b"\xff\xac"


def jbig2(im):
    w, h = im.size
    px = im.convert("1").load()
    at = lambda x, y: int(0 <= x < w and 0 <= y < h and px[x, y] == 0)
    mq = Mq()
    # Şablon 0, olağan uyarlanır pikseller
    near = [(-1, 0), (-2, 0), (-3, 0), (-4, 0), (3, -1), (2, -1), (1, -1), (0, -1), (-1, -1), (-2, -1), (-3, -1), (2, -2), (1, -2), (0, -2), (-1, -2), (-2, -2)]
    for y in range(h):
        for x in range(w):
            mq.put(sum(at(x + dx, y + dy) << i for i, (dx, dy) in enumerate(near)), at(x, y))
    region = struct.pack(">IIIIB", w, h, 0, 0, 0) + bytes([0, 3, 0xFF, 0xFD, 0xFF, 2, 0xFE, 0xFE, 0xFE]) + mq.done()
    seg = lambda n, kind, data: struct.pack(">IBBBI", n, kind, 0, 1, len(data)) + data
    return seg(0, 48, struct.pack(">IIIIBH", w, h, 0, 0, 0, 0)) + seg(1, 38, region)


def g4(im):
    b = io.BytesIO()
    im.convert("1").save(b, "TIFF", compression="group4")
    t = TiffImagePlugin.TiffImageFile(io.BytesIO(b.getvalue()))
    n, (o,) = t.tag_v2[279][0], t.tag_v2[273]
    return b.getvalue()[o:o + n], t.tag_v2[262] == 0


def photo(w, h):
    im = Image.new("RGB", (w, h))
    im.putdata([(x * 255 // w, y * 255 // h, int(127 + 120 * math.sin(x / 9) * math.cos(y / 7))) for y in range(h) for x in range(w)])
    ImageDraw.Draw(im).ellipse((w // 4, h // 4, w * 3 // 4, h * 3 // 4), fill=(250, 210, 60))
    return im


def drawing(w, h):
    im = Image.new("1", (w, h), 1)
    d = ImageDraw.Draw(im)
    for r in range(6, w // 2, 9):
        d.ellipse((w // 2 - r, h // 2 - r, w // 2 + r, h // 2 + r), outline=0)
    d.rectangle((4, 4, 40, 20), fill=0)
    d.line((0, h, w, 0), fill=0, width=3)
    return im


def resimler():
    ph, bw = photo(110, 80), drawing(130, 100)
    enc = lambda im, kind, **k: (lambda b: (im.save(b, kind, **k), b.getvalue())[1])(io.BytesIO())
    fax, black_one = g4(bw)
    pal = ph.quantize(16, dither=0)
    packed = bytearray()
    for y in range(80):
        row = [pal.getpixel((x, y)) for x in range(110)]
        packed += bytes(a << 4 | b for a, b in zip(row[::2], row[1::2]))
    soft = bytes(min(255, int(3 * math.hypot(x - 55, y - 40))) for y in range(80) for x in range(110))
    rgb = f"/Width 110 /Height 80 /BitsPerComponent 8 /ColorSpace /DeviceRGB"
    one = "/Width 130 /Height 100 /BitsPerComponent 1 /ColorSpace /DeviceGray"
    objs = [
        ("/Type /Catalog /Pages 2 0 R", None),
        ("/Type /Pages /Kids [3 0 R] /Count 1", None),
        (f"/Type /Page /Parent 2 0 R /MediaBox [0 0 {W} {H}] /Contents 4 0 R /Resources << /XObject << " + " ".join(f"/I{i} {i + 5} 0 R" for i in range(7)) + " >> >>", None),
        ("", b"0.85 0.9 1 rg 0 0 420 300 re f\n" + b"".join(b"q 110 0 0 %d %d %d cm /I%d Do Q\n" % (85 if i in (3, 4) else 80, 20 + i % 3 * 130, 200 - i // 3 * 95, i) for i in range(7))),
        (rgb + " /Filter /DCTDecode", enc(ph, "JPEG", quality=92, subsampling=2)),
        ("/Width 110 /Height 80 /Filter /JPXDecode", enc(ph, "JPEG2000", irreversible=False)),
        ("/Width 110 /Height 80 /ColorSpace /DeviceRGB /Filter /JPXDecode", enc(ph, "JPEG2000", irreversible=True, quality_mode="dB", quality_layers=[30, 42], tile_size=(64, 64))),
        (f"{one} /Filter /CCITTFaxDecode /DecodeParms << /K -1 /Columns 130 /Rows 100 /BlackIs1 {'false' if black_one else 'true'} >>" + ("" if black_one else " /Decode [1 0]"), fax),
        (f"{one} /Filter /JBIG2Decode", jbig2(bw)),
        (rgb + " /Filter /FlateDecode /SMask 12 0 R", zlib.compress(ph.tobytes())),
        (f"/Width 110 /Height 80 /BitsPerComponent 4 /ColorSpace [/Indexed /DeviceRGB 15 <{bytes(pal.getpalette()[:48]).hex()}>] /Filter [/ASCIIHexDecode /FlateDecode]", zlib.compress(bytes(packed)).hex().encode() + b">"),
        ("/Width 110 /Height 80 /BitsPerComponent 8 /ColorSpace /DeviceGray /Filter /FlateDecode", zlib.compress(soft)),
    ]
    b, at = bytearray(b"%PDF-1.7\n%\xe2\xe3\xcf\xd3\n"), []
    for i, (d, data) in enumerate(objs):
        at.append(len(b))
        if data is None:
            b += b"%d 0 obj\n<< %s >>\nendobj\n" % (i + 1, d.encode())
        else:
            kind = "/Type /XObject /Subtype /Image " if i >= 4 else ""
            b += b"%d 0 obj\n<< %s /Length %d >>\nstream\n" % (i + 1, (kind + d).encode(), len(data)) + data + b"\nendstream\nendobj\n"
    x = len(b)
    b += b"xref\n0 %d\n0000000000 65535 f \n" % (len(objs) + 1) + b"".join(b"%010d 00000 n \n" % o for o in at)
    b += b"trailer\n<< /Size %d /Root 1 0 R >>\nstartxref\n%d\n%%%%EOF\n" % (len(objs) + 1, x)
    open(os.path.join(out, "resimler.pdf"), "wb").write(b)


def parola():
    for name, alg in (("rc4", "RC4-128"), ("aes128", "AES-128"), ("aes256", "AES-256")):
        w = PdfWriter(clone_from=PdfReader(os.path.join(out, "belge.pdf")))
        w.encrypt("larp", "sahip", algorithm=alg)
        w.write(os.path.join(out, f"parola-{name}.pdf"))


belge()
resimler()
parola()
for n in ("belge", "resimler"):
    subprocess.run(["pdftoppm", "-r", "72", "-png", os.path.join(out, n + ".pdf"), os.path.join(out, n)], check=True)
for f in sorted(os.listdir(out)):
    print(f"{f}: {os.path.getsize(os.path.join(out, f))} bayt")
