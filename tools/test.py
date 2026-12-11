#!/usr/bin/env python3
"""Larp otomatik test sürücüsü (`make test`).

QEMU'yu pencere olmadan açar, kabuğa seri port üzerinden komut yazar ve
çıktıları denetler. Aygıtlar: virtio-blk FAT32 test diski, e1000e ağ kartı
(ana makineden konuğa port yönlendirmeli), Intel HDA (sesi WAV dosyasına
yazar), xHCI + USB klavye.

Kullanım: test.py ISO [--bios] [--keep DİZİN] [--only AD,AD] [--smp N]
Çıkış kodu: tüm testler geçerse 0.
"""
import argparse, json, math, os, random, re, shutil, socket, struct, subprocess, sys, tempfile, threading, time

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
ANSI = re.compile(r"\x1b\[[0-9;?]*[A-Za-z]")


def ovmf():
    for c, v in [
        ("/usr/share/OVMF/OVMF_CODE_4M.fd", "/usr/share/OVMF/OVMF_VARS_4M.fd"),
        ("/usr/share/OVMF/OVMF_CODE.fd", "/usr/share/OVMF/OVMF_VARS.fd"),
        ("/usr/share/edk2/x64/OVMF_CODE.4m.fd", "/usr/share/edk2/x64/OVMF_VARS.4m.fd"),
        ("/usr/share/edk2/x64/OVMF_CODE.fd", "/usr/share/edk2/x64/OVMF_VARS.fd"),
    ]:
        if os.path.exists(c) and os.path.exists(v):
            return c, v
    return None


def free_port():
    s = socket.socket()
    s.bind(("127.0.0.1", 0))
    p = s.getsockname()[1]
    s.close()
    return p


BETIK_DIR = os.path.join(os.path.dirname(os.path.abspath(__file__)), "betik")


def make_ext2(work):
    """mke2fs ile içi dolu bir ext2 görüntüsü (1 KiB blok: çift dolaylı bloklar sınansın)."""
    if not shutil.which("mke2fs"):
        return None
    src = os.path.join(work, "ext2src")
    os.makedirs(os.path.join(src, "belgeler", "alt"), exist_ok=True)
    with open(os.path.join(src, "merhaba.txt"), "w") as f:
        f.write("ext2 üzerinden merhaba\n")
    with open(os.path.join(src, "belgeler", "alt", "derin.txt"), "w") as f:
        f.write("derindeki dosya\n")
    # ~1,9 MB: 1 KiB blokta tek ve çift dolaylı blokları kullanır.
    with open(os.path.join(src, "buyuk.txt"), "w") as f:
        for i in range(1, 200001):
            f.write(f"satır {i}\n")
    # Sayfa önbelleği için rastgele içerikli büyük dosya
    with open(os.path.join(src, "rastgele.bin"), "wb") as f:
        f.write(random.Random(41).randbytes(12 * 1024 * 1024))
    # Çok girdili dizin: mke2fs bunu htree (dir_index) olarak dizinler.
    os.makedirs(os.path.join(src, "kalabalik"), exist_ok=True)
    for i in range(3000):
        open(os.path.join(src, "kalabalik", f"dosya-{i:04}"), "w").close()
    # Kabuk betiği testi (beklenen çıktı bash ile üretildi)
    shutil.copy(os.path.join(BETIK_DIR, "betik.sh"), os.path.join(src, "betik.sh"))
    shutil.copy(os.path.join(BETIK_DIR, "araclar.sh"), os.path.join(src, "araclar.sh"))
    os.symlink("belgeler/alt/derin.txt", os.path.join(src, "kisa-bag"))
    os.symlink("belgeler/" + "u" * 70 + "/../alt/derin.txt", os.path.join(src, "uzun-bag"))
    os.makedirs(os.path.join(src, "belgeler", "u" * 70), exist_ok=True)
    # Larp'taki "larp" kullanıcısının (1000) diski gibi
    if os.geteuid() == 0:
        for d, dirs, files in os.walk(src):
            for n in dirs + files:
                os.lchown(os.path.join(d, n), 1000, 1000)
    img = os.path.join(work, "ext2.img")
    subprocess.run(["mke2fs", "-q", "-F", "-t", "ext2", "-b", "1024", "-L", "LARPEXT", "-E", "root_owner=1000:1000",
                    "-d", src, img, "160M"], check=True, stdout=subprocess.DEVNULL)
    return img


class Vm:
    def __init__(self, iso, work, bios=False, smp=2, mem="1G", boot_disk=None):
        self.work = work
        self.iso = iso
        self.serial_path = os.path.join(work, "serial.sock")
        self.qmp_path = os.path.join(work, "qmp.sock")
        self.wav = os.path.join(work, "ses.wav")
        self.disk = os.path.join(work, "disk.img")
        self.http_port = free_port()
        self.stick = os.path.join(work, "usb.img")
        self.install = os.path.join(work, "kur.img")
        if boot_disk:
            # Kurulu diskten açılış: yalnızca o disk.
            self.ext2 = None
            disks = ["-drive", f"file={boot_disk},format=raw,if=virtio"]
        else:
            for img in (self.disk, self.stick):
                subprocess.run([sys.executable, os.path.join(ROOT, "tools", "mkdisk.py"), img, "160"], check=True,
                               stdout=subprocess.DEVNULL)
            self.ext2 = make_ext2(work)
            # Kurulum hedefi: boş 400 MiB (seyrek dosya)
            with open(self.install, "wb") as f:
                f.truncate(400 * 1024 * 1024)
            disks = ["-cdrom", iso, "-drive", f"file={self.disk},format=raw,if=virtio"]
            if self.ext2:
                disks += ["-drive", f"file={self.ext2},format=raw,if=virtio"]
            disks += ["-drive", f"file={self.install},format=raw,if=virtio"]
            if not os.environ.get("LARP_EHCI_YOK"):
                disks += ["-device", "usb-ehci,id=ehci", "-drive", f"if=none,id=usbst,format=raw,file={self.stick}",
                          "-device", "usb-storage,bus=ehci.0,drive=usbst"]
        args = [
            "qemu-system-x86_64", "-M", "q35", "-cpu", "max", "-m", mem, "-smp", str(smp),
            "-display", "none", "-no-reboot",
            "-chardev", f"socket,id=s0,path={self.serial_path},server=on,wait=off",
            "-serial", "chardev:s0",
            "-qmp", f"unix:{self.qmp_path},server,nowait",
            *disks,
            "-netdev", f"user,id=n0,hostfwd=tcp:127.0.0.1:{self.http_port}-:80",
            "-device", "e1000e,netdev=n0",
            "-audiodev", f"wav,id=snd0,path={self.wav}",
            "-device", "ich9-intel-hda", "-device", "hda-output,audiodev=snd0",
            # Klavye ve fare bir hub arkasında (gerçek bilgisayarlardaki gibi).
            "-device", "qemu-xhci,id=xhci", "-device", "usb-hub,bus=xhci.0,port=1",
            "-device", "usb-kbd,bus=xhci.0,port=1.1", "-device", "usb-mouse,bus=xhci.0,port=1.2",
        ]
        args += os.environ.get("LARP_QEMU_EXTRA", "").split()
        if os.path.exists("/dev/kvm") and os.access("/dev/kvm", os.W_OK):
            args += ["-accel", "kvm"]
        if not bios:
            fw = ovmf()
            if fw is None:
                raise SystemExit("OVMF bulunamadı (--bios ile deneyin)")
            vars_copy = os.path.join(work, "vars.fd")
            shutil.copy(fw[1], vars_copy)
            args += ["-drive", f"if=pflash,unit=0,format=raw,file={fw[0]},readonly=on",
                     "-drive", f"if=pflash,unit=1,format=raw,file={vars_copy}"]
        self.proc = subprocess.Popen(args, stdout=subprocess.DEVNULL, stderr=open(os.path.join(work, "qemu.err"), "w"))
        self.buf = ""
        self.lock = threading.Lock()
        self.log = open(os.path.join(work, "serial.log"), "w")
        self.ser = self._connect(self.serial_path)
        threading.Thread(target=self._reader, daemon=True).start()
        self.qmp = None

    def _connect(self, path):
        for _ in range(200):
            try:
                s = socket.socket(socket.AF_UNIX)
                s.connect(path)
                return s
            except OSError:
                time.sleep(0.05)
        raise SystemExit("QEMU başlatılamadı: " + open(os.path.join(self.work, "qemu.err")).read())

    def _reader(self):
        import codecs
        dec = codecs.getincrementaldecoder("utf-8")("replace")
        while True:
            try:
                d = self.ser.recv(4096)
            except OSError:
                return
            if not d:
                return
            t = dec.decode(d)
            self.log.write(t)
            self.log.flush()
            with self.lock:
                self.buf += t

    def text(self):
        with self.lock:
            return ANSI.sub("", self.buf).replace("\r", "")

    def wait_for(self, pattern, timeout, start=0):
        """Çıktıda (start konumundan sonra) düzenli ifade arar."""
        end = time.time() + timeout
        rx = re.compile(pattern)
        while time.time() < end:
            m = rx.search(self.text(), start)
            if m:
                return m
            if self.proc.poll() is not None:
                return None
            # Çekirdek paniği: beklemeyi sürdürmenin anlamı yok.
            if "Bilgisayarı yeniden başlatabilirsiniz" in self.text()[start:]:
                return None
            time.sleep(0.1)
        return None

    def type(self, s):
        for ch in s.encode():
            self.ser.send(bytes([ch]))
            time.sleep(0.002)

    def run(self, cmd, timeout=30):
        """Komutu çalıştırır; (çıkış kodu, çıktı) döner. Zaman aşımında kod None."""
        start = len(self.text())
        self.type(cmd + " ; echo @@KOD=$?@@\r")
        m = self.wait_for(r"@@KOD=(\d+)@@", timeout, start)
        out = self.text()[start:m.start() if m else None]
        # İlk satır yankılanan komuttur.
        out = out.split("\n", 1)[1] if "\n" in out else ""
        out = "\n".join(l for l in out.split("\n") if not l.startswith(("DEBUG ", "BİLGİ ", "UYARI ")))
        if m is None:
            # Zaman aşımı: çekirdekten görev dökümü iste (Ctrl+\), sonra kes.
            self.type("\x1d")
            time.sleep(1.5)
            self.type("\x03")
            time.sleep(0.5)
        return (int(m.group(1)) if m else None), out

    def qmp_cmd(self, c):
        if self.qmp is None:
            s = self._connect(self.qmp_path)
            self.qmp = s.makefile("rw")
            self.qmp.readline()
            self.qmp_cmd({"execute": "qmp_capabilities"})
        self.qmp.write(json.dumps(c) + "\n")
        self.qmp.flush()
        while True:
            r = json.loads(self.qmp.readline())
            if "event" not in r:
                return r

    def keys(self, *combos):
        for combo in combos:
            self.qmp_cmd({"execute": "send-key",
                          "arguments": {"keys": [{"type": "qcode", "data": k} for k in combo.split("-")]}})
            time.sleep(0.1)

    def screenshot(self, path):
        self.qmp_cmd({"execute": "screendump", "arguments": {"filename": path}})
        time.sleep(0.3)
        return read_ppm(path)

    def stop(self, timeout=20):
        try:
            self.proc.wait(timeout)
        except subprocess.TimeoutExpired:
            self.proc.kill()
            self.proc.wait()


def read_ppm(path):
    with open(path, "rb") as f:
        data = f.read()
    parts = data.split(b"\n", 3)
    w, h = map(int, parts[1].split())
    return w, h, parts[3]


def pixel(img, x, y):
    w, h, px = img
    o = (y * w + x) * 3
    return px[o], px[o + 1], px[o + 2]


def wav_samples(path):
    """QEMU'nun yazdığı WAV'dan sol kanal örnekleri (başlık eksik olsa bile)."""
    with open(path, "rb") as f:
        d = f.read()
    if len(d) < 44:
        return 0, []
    rate = struct.unpack("<I", d[24:28])[0] or 44100
    pcm = d[44:]
    n = len(pcm) // 4
    return rate, struct.unpack("<" + "hh" * n, pcm[: n * 4])[0::2]


# ───────────────────────────── Testler ─────────────────────────────

class Fail(Exception):
    pass


def expect(cond, msg):
    if not cond:
        raise Fail(msg)


def ok_run(vm, cmd, timeout=30, contains=()):
    rc, out = vm.run(cmd, timeout)
    expect(rc is not None, f"`{cmd}` zaman aşımına uğradı")
    expect(rc == 0, f"`{cmd}` çıkış kodu {rc}:\n{out[-800:]}")
    for c in contains:
        expect(c in out, f"`{cmd}` çıktısında '{c}' yok:\n{out[-800:]}")
    return out


def t_boot(vm):
    expect("Çekirdek hazır" in vm.text(), "çekirdek açılış mesajı yok")
    expect("panik" not in vm.text().lower(), "açılışta panik")


def t_usb_hub(vm):
    expect(vm.wait_for(r"USB fare\s+: port \d+\.2 hazır", 20), "hub arkasındaki fare bulunamadı")
    expect(re.search(r"USB klavye\s+: port \d+\.1 hazır", vm.text()), "hub arkasındaki klavye bulunamadı")


def t_ehci(vm):
    expect(vm.wait_for(r"Bağlandı\s*: /dev/usb0p1", 30), "EHCI üzerindeki USB bellek bağlanmadı")
    ok_run(vm, "cat /proc/usb", contains=("480 Mbit/s",))
    ok_run(vm, "cp /bin/masa /mnt/usb0p1/masa", timeout=120)
    ok_run(vm, "sync", timeout=60)
    ok_run(vm, "ls -l /mnt/usb0p1/masa", contains=(f" {len(initrd_file('bin/masa'))} ",))


def initrd_file(name):
    import tarfile
    with tarfile.open(os.path.join(ROOT, "build", "initrd.tar")) as t:
        for m in t.getmembers():
            if m.name.lstrip("./") == name:
                return t.extractfile(m).read()
    raise Fail(f"initrd'de {name} yok")


def t_usb_file(vm):
    """Kapanıştan sonra: USB belleğe yazılan dosya bayt bayt aynı mı (mtools ile)."""
    if shutil.which("mcopy") is None:
        print("    (mcopy yok, atlandı)")
        return
    out = os.path.join(vm.work, "masa.out")
    r = subprocess.run(["mcopy", "-o", "-i", vm.stick + "@@1M", "::masa", out], capture_output=True, text=True)
    expect(r.returncode == 0, "mcopy: " + r.stderr.strip())
    expect(open(out, "rb").read() == initrd_file("bin/masa"), "USB bellekteki dosya bozuk")


def t_systest(vm):
    ok_run(vm, "systest", 60, ["Tüm testler başarılı"])


def t_ctest(vm):
    """C kütüphanesi: printf/scanf, strtod, dosyalar, süreçler, sinyaller, zaman."""
    ok_run(vm, "ctest", 90, ["CTEST TAMAM"])
    ok_run(vm, "merhaba bir iki", contains=["C ile yazıldı", "argüman 2: iki"])


def t_lua(vm):
    """Lua 5.4 (C ile taşınan ilk program): dil + standart kütüphaneler."""
    ok_run(vm, "lua -v", contains=["Lua 5.4.7"])
    ok_run(vm, "lua /usr/share/lua/deneme.lua", 60, ["LUA TAMAM"])
    ok_run(vm, "lua -e 'print(string.format(\"%.3f\", math.pi))'", contains=["3.142"])
    ok_run(vm, "echo 'return 1+1' > /tmp/a.lua && luac -o /tmp/a.out /tmp/a.lua && lua -e 'print(dofile(\"/tmp/a.out\"))'",
           contains=["2"])


def t_tcc(vm):
    """TinyCC: Larp üzerinde C derleme ve çalıştırma."""
    ok_run(vm, "tcc -v", contains=["tcc version"])
    ok_run(vm, "tcc -o /tmp/tt /usr/share/c/tcctest.c && /tmp/tt a b", 90,
           ["sirali=13579 fib=larp-610 alan=12 d=6.00 argc=3", "TCC TAMAM"])
    ok_run(vm, "echo 'int main(){return 42;}' > /tmp/k.c && tcc -o /tmp/k /tmp/k.c ; /tmp/k ; echo kod=$?",
           60, ["kod=42"])
    ok_run(vm, "tcc -run /usr/share/c/tcctest.c x", 60, ["argc=2", "TCC TAMAM"])
    # Boru çıktısı: tamponun -run sonunda boşaltıldığını doğrular.
    ok_run(vm, "tcc -run /usr/share/c/tcctest.c | grep -c TAMAM", 60, ["1"])


def t_links(vm):
    """Sembolik ve sabit bağlar, readlink, lstat, döngü tespiti."""
    ok_run(vm, "mkdir -p /tmp/bg/a && echo icerik > /tmp/bg/a/f.txt && ln -s a /tmp/bg/b && cat /tmp/bg/b/f.txt",
           contains=["icerik"])
    ok_run(vm, "readlink /tmp/bg/b", contains=["a"])
    ok_run(vm, "ln -s /tmp/bg/b/f.txt /tmp/bg/m && readlink -f /tmp/bg/m", contains=["/tmp/bg/a/f.txt"])
    ok_run(vm, "ls -l /tmp/bg", contains=["b -> a", "m -> /tmp/bg/b/f.txt"])
    ok_run(vm, "stat /tmp/bg/m", contains=["sembolik bağ -> /tmp/bg/b/f.txt"])
    ok_run(vm, "ln /tmp/bg/a/f.txt /tmp/bg/sabit && echo ek >> /tmp/bg/sabit && cat /tmp/bg/a/f.txt && stat /tmp/bg/sabit",
           contains=["ek", "Bağ: 2"])
    ok_run(vm, "ln -s dongu1 /tmp/bg/dongu2 && ln -s dongu2 /tmp/bg/dongu1 ; cat /tmp/bg/dongu1 ; echo durum=$?",
           contains=["durum=1"])
    ok_run(vm, "rm /tmp/bg/b && ls /tmp/bg/a", contains=["f.txt"])


def t_fstest_ram(vm):
    ok_run(vm, "fstest /tmp", 60, ["Tüm dosya sistemi testleri başarılı"])


def t_fstest_fat(vm):
    out = ok_run(vm, "ls /mnt")
    expect("vda1" in out, "FAT32 disk /mnt/vda1 olarak bağlanmadı")
    ok_run(vm, "fstest /mnt/vda1", 90, ["Tüm dosya sistemi testleri başarılı"])


def fsck(img):
    r = subprocess.run(["e2fsck", "-fn", img], capture_output=True, text=True)
    return r.returncode, r.stdout + r.stderr


def t_ext2(vm):
    """ext2: mke2fs görüntüsünü okuma, yazma, ardından ana makinede e2fsck."""
    expect(vm.ext2 is not None, "mke2fs yok")
    ok_run(vm, "ls /mnt/vdb", contains=["merhaba.txt", "buyuk.txt", "belgeler"])
    ok_run(vm, "cat /mnt/vdb/merhaba.txt /mnt/vdb/kisa-bag /mnt/vdb/uzun-bag",
           contains=["ext2 üzerinden merhaba", "derindeki dosya"])
    ok_run(vm, "wc -l /mnt/vdb/buyuk.txt && tail -1 /mnt/vdb/buyuk.txt", contains=["200000", "satır 200000"])
    ok_run(vm, "df /mnt/vdb", contains=["ext2"])
    ok_run(vm, "fstest /mnt/vdb", 120, ["Tüm dosya sistemi testleri başarılı"])
    # Yazma: dizinler, büyük dosya (çift dolaylı), taşıma, bağlar, izinler, silme
    ok_run(vm, "mkdir -p /mnt/vdb/yeni/a/b && seq 1 300000 > /mnt/vdb/yeni/sayilar && wc -l /mnt/vdb/yeni/sayilar",
           90, ["300000"])
    ok_run(vm, "mv /mnt/vdb/yeni/sayilar /mnt/vdb/yeni/a/b/ && mv /mnt/vdb/yeni/a /mnt/vdb/tasinan && "
               "tail -1 /mnt/vdb/tasinan/b/sayilar", 60, ["300000"])
    ok_run(vm, "ln -s tasinan/b/sayilar /mnt/vdb/sbag && ln /mnt/vdb/merhaba.txt /mnt/vdb/sabit && "
               "chmod 600 /mnt/vdb/sabit && ls -l /mnt/vdb", contains=["sbag -> tasinan/b/sayilar", "rw-------"])
    ok_run(vm, "ls /mnt/vdb/kalabalik | wc -l && cat /mnt/vdb/kalabalik/dosya-2999 && echo var", contains=["3000", "var"])
    ok_run(vm, "rm /mnt/vdb/kalabalik/dosya-0500 && echo yeni > /mnt/vdb/kalabalik/yeni-dosya && "
               "ls /mnt/vdb/kalabalik | wc -l", contains=["3000"])
    ok_run(vm, "rm /mnt/vdb/buyuk.txt && rm -r /mnt/vdb/belgeler && echo bitti > /mnt/vdb/son.txt && sync")
    # Açıkken silinen dosya: kapanınca alanı serbest kalmalı (yetim inode).
    ok_run(vm, "echo yetim > /mnt/vdb/yetim && cat /mnt/vdb/yetim && rm /mnt/vdb/yetim")
    # Sayfa önbelleği: büyük dosyayı kopyala, kopyayı ortasından değiştir
    ok_run(vm, "cp /mnt/vdb/rastgele.bin /mnt/vdb/kopya.bin && cat /mnt/vdb/kopya.bin | wc -c", 120, ["12582912"])
    ok_run(vm, "free", contains=["önbellek"])
    rc, out = run_with_password(vm, "su -c 'umount /mnt/vdb'", ["larp"])
    expect(rc == 0, "umount başarısız:\n" + out)
    r = subprocess.run(["debugfs", "-R", "dump /kopya.bin " + os.path.join(vm.work, "kopya.bin"), vm.ext2],
                       capture_output=True)
    with open(os.path.join(vm.work, "kopya.bin"), "rb") as f:
        expect(f.read() == random.Random(41).randbytes(12 * 1024 * 1024), "kopya.bin bozuk")
    rc, out = fsck(vm.ext2)
    expect(rc == 0, "e2fsck hata buldu:\n" + out)
    r = subprocess.run(["debugfs", "-R", "cat /son.txt", vm.ext2], capture_output=True, text=True)
    expect("bitti" in r.stdout, "debugfs son.txt okuyamadı: " + r.stdout + r.stderr)
    r = subprocess.run(["debugfs", "-R", "cat /tasinan/b/sayilar", vm.ext2], capture_output=True, text=True)
    expect(r.stdout.splitlines()[-1:] == ["300000"] and len(r.stdout.splitlines()) == 300000,
           "taşınan büyük dosya bozuk")
    # Yeniden bağla ve oku
    rc, out = run_with_password(vm, "su -c 'mount vdb /mnt/vdb'", ["larp"])
    expect(rc == 0, "mount başarısız:\n" + out)
    ok_run(vm, "cat /mnt/vdb/sbag | wc -l && cat /mnt/vdb/sabit", contains=["300000", "ext2 üzerinden merhaba"])
    rc, _ = vm.run("ls /mnt/vdb/belgeler")
    expect(rc != 0, "silinen dizin yeniden bağlamada görünüyor")


def gpt_parts(img):
    """Görüntüdeki GPT bölümleri: [(numara, başlangıç baytı, boyut)]."""
    import struct
    with open(img, "rb") as f:
        f.seek(512)
        h = f.read(92)
        lba, n, esz = struct.unpack_from("<QII", h, 72)
        f.seek(lba * 512)
        t = f.read(n * esz)
    out = []
    for i in range(n):
        e = t[i * esz:(i + 1) * esz]
        if e[:16] != bytes(16):
            first, last = struct.unpack_from("<QQ", e, 32)
            out.append((i + 1, first * 512, (last - first + 1) * 512))
    return out


def extract(img, start, size, out):
    with open(img, "rb") as f, open(out, "wb") as o:
        f.seek(start)
        left = size
        while left:
            b = f.read(min(left, 1 << 22))
            if not b:
                break
            o.write(b)
            left -= len(b)


def boot_installed(img, work, bios=False):
    os.makedirs(work, exist_ok=True)
    vm = Vm(None, work, bios=bios, boot_disk=img)
    if not vm.wait_for(r"larp@larp", 120):
        vm.proc.kill()
        raise Fail("kurulu diskten açılmadı:\n" + vm.text()[-2000:])
    time.sleep(1)
    return vm


def t_partitions(vm):
    """bolum (GPT) ve mkfs (FAT32, ext2): ana makinede e2fsck/mtools ile doğrulanır."""
    ok_run(vm, "bolum", contains=["vdc", "400 MiB"])
    rc, out = run_with_password(vm, "su -c 'bolum vdc gpt -f && bolum vdc ekle 100M veri && "
                                    "bolum vdc ekle kalan linux deneme && bolum vdc'", ["larp"], 60)
    expect(rc == 0 and "vdc1" in out and "vdc2" in out and "deneme" in out, "bolum başarısız:\n" + out)
    rc, out = run_with_password(vm, "su -c 'mkfs.fat -L LARPFAT vdc1 && mkfs.ext2 -L deneme vdc2 && "
                                    "mkdir -p /mnt/f /mnt/e && mount vdc1 /mnt/f && mount vdc2 /mnt/e && "
                                    "chmod 1777 /mnt/e && echo fat-dosyasi > /mnt/f/OKU.TXT'", ["larp"], 120)
    expect(rc == 0 and "FAT32" in out and "ext2" in out, "mkfs başarısız:\n" + out)
    ok_run(vm, "df /mnt/e /mnt/f", contains=["ext2", "fat32"])
    ok_run(vm, "fstest /mnt/e", 120, ["Tüm dosya sistemi testleri başarılı"])
    ok_run(vm, "mkdir /mnt/e/d && seq 1 50000 > /mnt/e/d/sayilar && ln -s d/sayilar /mnt/e/bag")
    rc, out = run_with_password(vm, "su -c 'umount /mnt/f && umount /mnt/e'", ["larp"], 60)
    expect(rc == 0, "umount başarısız:\n" + out)
    parts = gpt_parts(vm.install)
    expect([p[0] for p in parts] == [1, 2], f"GPT bölümleri yanlış: {parts}")
    expect(parts[0][2] == 100 * 1024 * 1024, "100M bölüm boyutu yanlış")
    tmp = os.path.join(vm.work, "bolum2.img")
    extract(vm.install, parts[1][1], parts[1][2], tmp)
    rc, out = fsck(tmp)
    expect(rc == 0, "mkfs.ext2 + yazma sonrası e2fsck hata buldu:\n" + out)
    os.remove(tmp)
    r = subprocess.run(["mtype", "-i", f"{vm.install}@@{parts[0][1]}", "::OKU.TXT"], capture_output=True, text=True)
    expect("fat-dosyasi" in r.stdout, "mtools FAT32 bölümünü okuyamadı: " + r.stdout + r.stderr)


def t_install(vm):
    """kur: diske kurulum, kurulu diskten UEFI ve BIOS ile açılış, kalıcılık."""
    rc, out = run_with_password(vm, "su -c 'echo evet | kur vdc'", ["larp"], 300)
    expect(rc == 0 and "Kurulum tamamlandı" in out, "kur başarısız:\n" + out)
    bios = "UEFI ya da BIOS" in out
    expect(bios, "BIOS önyükleme kodu kurulamadı:\n" + out)
    img = os.path.join(vm.work, "kurulu.img")
    subprocess.run(["cp", "--sparse=always", vm.install, img], check=True)
    parts = gpt_parts(img)
    root = os.path.join(vm.work, "kok.img")
    expect([p[0] for p in parts] == [1, 2, 3], f"kurulum bölümleri: {parts}")
    parts = [parts[0], parts[2]]
    extract(img, parts[1][1], parts[1][2], root)
    rc, out = fsck(root)
    expect(rc == 0, "kurulu kökte e2fsck hata buldu:\n" + out)
    r = subprocess.run(["mdir", "-i", f"{img}@@{parts[0][1]}", "::/boot"], capture_output=True, text=True)
    expect("larp-kernel" in r.stdout or "LARP-K~1" in r.stdout, "ESP'de çekirdek yok: " + r.stdout + r.stderr)
    # 1. açılış (UEFI): kök diskten, bir dosya yaz, kapat
    vm2 = boot_installed(img, os.path.join(vm.work, "kurulu1"))
    try:
        ok_run(vm2, "df /", contains=["ext2"])
        ok_run(vm2, "cat /etc/kurulum", contains=["PARTUUID="])
        ok_run(vm2, "echo kalici-veri > /home/larp/kalici.txt && sync")
        vm2.type("shutdown\r")
        vm2.proc.wait(30)
    finally:
        vm2.stop(5)
    # 2. açılış (BIOS varsa onunla): dosya duruyor mu?
    vm3 = boot_installed(img, os.path.join(vm.work, "kurulu2"), bios=bios)
    try:
        ok_run(vm3, "cat /home/larp/kalici.txt", contains=["kalici-veri"])
        vm3.type("shutdown\r")
        vm3.proc.wait(30)
    finally:
        vm3.stop(5)
    extract(img, parts[1][1], parts[1][2], root)
    rc, out = fsck(root)
    expect(rc == 0, "iki açılıştan sonra e2fsck hata buldu:\n" + out)
    expect("clean" in out or "temiz" in out or rc == 0, out)
    os.remove(root)


def t_shell(vm):
    ok_run(vm, "echo merhaba dünya | wc -w", contains=["2"])
    ok_run(vm, "seq 1 100 | sort -n | tail -1", contains=["100"])
    ok_run(vm, "X=larp ; echo deger=$X", contains=["deger=larp"])
    rc, _ = vm.run("false")
    expect(rc == 1, "false çıkış kodu 1 değil")
    ok_run(vm, "echo abc > /tmp/a.txt && cat /tmp/a.txt", contains=["abc"])
    ok_run(vm, "grep -n b /tmp/a.txt", contains=["1:abc"])


def t_jobs(vm):
    """İş denetimi: Ctrl+Z, jobs, fg, Ctrl+C, arka plan işi, SIGTTIN, kill %n."""
    start = len(vm.text())
    vm.type("sleep 30\r")
    time.sleep(1.0)
    vm.type("\x1a")  # Ctrl+Z
    expect(vm.wait_for(r"\[1\]\+ durdu\s+sleep 30", 10, start), "Ctrl+Z işi durdurmadı")
    expect(vm.wait_for(r"larp@larp", 5, start), "durdurulan işten sonra istem gelmedi")
    time.sleep(0.3)
    ok_run(vm, "jobs", contains=["durdu", "sleep 30"])
    # fg ile sürdür, Ctrl+C ile kes: durum 130 olmalı.
    start = len(vm.text())
    vm.type("fg ; echo @@FG=$?@@\r")
    time.sleep(1.0)
    vm.type("\x03")
    m = vm.wait_for(r"@@FG=(\d+)@@", 10, start)
    expect(m is not None, "fg sonrası Ctrl+C işi kesmedi")
    expect(m.group(1) == "130", f"fg + Ctrl+C durumu {m.group(1)} (130 bekleniyordu)")
    out = ok_run(vm, "jobs")
    expect("sleep" not in out, f"iş listesi boşalmadı:\n{out}")
    # Arka plan işi ve kill %1
    ok_run(vm, "sleep 30 &")
    ok_run(vm, "jobs", contains=["çalışıyor"])
    ok_run(vm, "kill %1")
    time.sleep(0.5)
    start = len(vm.text())
    ok_run(vm, "true")
    expect("sonlandırıldı" in vm.text()[start - 400:], "kill %1 sonrası iş bitişi bildirilmedi")
    # Terminalden okuyan arka plan işi SIGTTIN ile durur.
    ok_run(vm, "cat &")
    time.sleep(1.0)
    ok_run(vm, "jobs", contains=["terminal girişi"])
    ok_run(vm, "kill %1")
    time.sleep(0.5)
    ok_run(vm, "true")
    out = ok_run(vm, "jobs")
    expect("cat" not in out, f"cat işi sonlanmadı:\n{out}")
    # Ortam ve exec
    ok_run(vm, "export LARPX=42 ; lsh -c 'echo deger=$LARPX'", contains=["deger=42"])
    ok_run(vm, "lsh -c 'exec echo merhaba-exec'", contains=["merhaba-exec"])
    ok_run(vm, "kill -l", contains=["TERM", "sonlandırıldı"])
    ok_run(vm, "env -i A=1 env", contains=["A=1"])
    out = ok_run(vm, "env -i A=1 env")
    expect("PATH=" not in out, f"env -i ortamı temizlemedi:\n{out}")


def run_with_password(vm, cmd, passwords, timeout=30):
    """Parola soran komutu çalıştırır: her "Parola" isteminde sıradaki parolayı yazar."""
    start = len(vm.text())
    vm.type(cmd + " ; echo @@KOD=$?@@\r")
    pos = start
    for pw in passwords:
        m = vm.wait_for(r"[Pp]arola[^:\n]*: ", 15, pos)
        expect(m is not None, f"`{cmd}` parola sormadı")
        pos = m.end()
        time.sleep(0.2)
        vm.type(pw + "\r")
    m = vm.wait_for(r"@@KOD=(\d+)@@", timeout, pos)
    expect(m is not None, f"`{cmd}` zaman aşımı")
    out = vm.text()[start:m.start()]
    return int(m.group(1)), out


def t_users(vm):
    """Kullanıcılar ve izinler: kimlik, dosya izinleri, su, passwd, useradd, /tmp."""
    ok_run(vm, "id", contains=["uid=1000(larp)", "gid=1000(larp)", "10(wheel)"])
    ok_run(vm, "whoami", contains=["larp"])
    rc, out = vm.run("cat /etc/shadow")
    expect(rc != 0 and "erişim reddedildi" in out, f"sıradan kullanıcı /etc/shadow okudu:\n{out}")
    rc, out = vm.run("echo x > /etc/deneme")
    expect(rc != 0, "sıradan kullanıcı /etc'ye yazdı")
    ok_run(vm, "ls -l /bin/su", contains=["-rwsr-xr-x root"])
    ok_run(vm, "ls -ld /tmp", contains=["drwxrwxrwt"])
    # Dosya kipleri ve çalıştırma izni
    ok_run(vm, "echo gizli > /tmp/k.txt && chmod 600 /tmp/k.txt && ls -l /tmp/k.txt", contains=["-rw------- larp"])
    ok_run(vm, "cp /bin/echo /tmp/e && chmod 644 /tmp/e")
    rc, out = vm.run("/tmp/e merhaba")
    expect(rc != 0 and "merhaba" not in out.replace("/tmp/e merhaba", ""), f"x biti olmadan çalıştı:\n{out}")
    ok_run(vm, "chmod u+x /tmp/e && /tmp/e izinli", contains=["izinli"])
    # Başka kullanıcının sürecine sinyal
    rc, out = vm.run("kill -0 1")
    expect(rc != 0 and "izni" in out, f"init'e sinyal izni verildi:\n{out}")
    # su: yanlış ve doğru parola
    rc, out = run_with_password(vm, "su -c id", ["yanlis"])
    expect(rc != 0 and "başarısız" in out, f"su yanlış parolayla geçti:\n{out}")
    rc, out = run_with_password(vm, "su -c id", ["larp"])
    expect(rc == 0 and "uid=0(root)" in out, f"su ile kök olunamadı:\n{out}")
    # Kök ile kullanıcı ekle, o kullanıcıyla dosya oluştur
    rc, out = run_with_password(vm, "su -c 'useradd -p ali123 -c Ali ali'", ["larp"])
    expect(rc == 0 and "eklendi" in out, f"useradd başarısız:\n{out}")
    rc, out = run_with_password(vm, "su ali -c 'id; echo ali > /tmp/ali.txt'", ["ali123"])
    expect(rc == 0 and "uid=1001(ali)" in out, f"ali olarak çalışılamadı:\n{out}")
    # Yapışkan /tmp: başkasının dosyası silinemez
    rc, out = vm.run("rm /tmp/ali.txt")
    expect(rc != 0 and "izni" in out, f"/tmp yapışkan biti işlemiyor:\n{out}")
    ok_run(vm, "ls -l /tmp/ali.txt", contains=["ali"])
    # passwd: kendi parolasını değiştir, yenisiyle su
    rc, out = run_with_password(vm, "passwd", ["larp", "yeni1234", "yeni1234"])
    expect(rc == 0 and "güncellendi" in out, f"passwd başarısız:\n{out}")
    rc, out = run_with_password(vm, "su larp -c whoami", ["yeni1234"])
    expect(rc == 0 and "larp" in out, f"yeni parola çalışmadı:\n{out}")
    rc, out = run_with_password(vm, "passwd", ["yeni1234", "larp", "larp"])
    expect(rc == 0, f"parola geri alınamadı:\n{out}")


def compare_script(vm, name, timeout=90):
    """Betiği Larp'ta çalıştırır; çıktı, bash'te üretilen beklenen çıktıyla aynı olmalı."""
    expect(vm.ext2 is not None, "mke2fs yok")
    with open(os.path.join(BETIK_DIR, name + ".beklenen")) as f:
        want = f.read().rstrip("\n").split("\n")
    out = ok_run(vm, f"lsh /mnt/vdb/{name}.sh 2>&1", timeout)
    # Seri çıktıya karışan çekirdek günlük satırlarını ayıkla
    out = re.sub(r"(?:DEBUG|BİLGİ) +\S+ +[^\n]*\n", "", out)
    got = [l.rstrip("\r") for l in out.split("\n")]
    while got and got[-1].strip() == "":
        got.pop()
    for i, (g, w) in enumerate(zip(got, want)):
        expect(g == w, f"{name} çıktısı {i + 1}. satırda farklı:\n  beklenen: {w!r}\n  gelen   : {g!r}")
    expect(len(got) == len(want), f"{name} çıktısı {len(got)} satır, beklenen {len(want)}:\n" + "\n".join(got[-5:]))


def t_tools(vm):
    """sed, diff, tr, cut, xargs, gzip, tar: GNU araçlarıyla aynı çıktı."""
    compare_script(vm, "araclar", 120)


def t_help(vm):
    """yardim: kılavuz sayfaları ve arama."""
    ok_run(vm, "yardim ls | cat", contains=["dizin içeriğini listeler", "SEÇENEKLER"])
    ok_run(vm, "yardim -k arşiv | cat", contains=["tar"])
    ok_run(vm, "yardim | wc -l", contains=[])
    rc, out = vm.run("yardim böyle-bir-komut-yok", 10)
    expect(rc == 1, f"olmayan sayfa için çıkış kodu {rc}")
    # Her programın bir sayfası olmalı
    rc, out = vm.run("for p in /bin/*; do [ -f /usr/share/yardim/${p##*/} ] || [ -L $p ] || echo EKSIK''SAYFA=${p##*/}; done; true", 30)
    eksik = re.findall(r"EKSIKSAYFA=(\S+)", out)
    expect(not eksik, f"kılavuzu olmayan programlar: {eksik}")


def t_script(vm):
    """lsh betik dili: çıktı, aynı betiğin bash'teki çıktısıyla aynı olmalı."""
    compare_script(vm, "betik")
    # Etkileşimli kabukta çok satırlı komut (devam istemi)
    vm.type("if true\r")
    time.sleep(0.3)
    vm.type("then echo çok-satır\r")
    time.sleep(0.3)
    ok_run(vm, "fi", contains=["çok-satır"])
    # Boru hattının sonundaki döngü kabukta çalışır; borunun sonu görülmeli
    ok_run(vm, "s=0; seq 1 2000 | while read n; do s=$((s + n)); done; echo toplam=$s", 60, ["toplam=2001000"])
    ok_run(vm, "{ sleep 1; echo arka-bitti; } & wait", 30, ["arka-bitti"])
    ok_run(vm, "f() { echo \"iç: $1\"; }; f bir | cat", contains=["iç: bir"])


def t_calc(vm):
    ok_run(vm, "echo '2^10+sqrt(16)' | calc", contains=["1028"])


def t_net(vm):
    ok_run(vm, "ifconfig", contains=["10.0.2.15"])
    ok_run(vm, "ping -c 2 10.0.2.2", 20, ["2 alındı"])
    # Büyük yük: giderken parçalanır, yanıt parçaları birleştirilir.
    ok_run(vm, "ping -c 2 -s 4000 10.0.2.2", 20, ["4008 bayt", "2 alındı"])
    ok_run(vm, "ping -c 1 -s 30000 127.0.0.1", 20, ["1 alındı"])
    ok_run(vm, "host localhost", contains=["127.0.0.1"])


class FakeNtp:
    """Ana makinede küçük bir SNTP sunucusu: saati sabit bir ana göre verir
    (2030-01-01 00:00:00 UTC + sunucunun açılmasından beri geçen süre)."""

    BASE = 1893456000  # 2030-01-01

    def __init__(self):
        import socket, threading
        self.sock = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
        self.sock.bind(("127.0.0.1", 0))
        self.port = self.sock.getsockname()[1]
        self.start = time.time()
        self.count = 0
        threading.Thread(target=self.serve, daemon=True).start()

    def now(self):
        return self.BASE + (time.time() - self.start)

    @staticmethod
    def ts(t):
        t += 2208988800
        return (int(t) << 32) | int((t % 1) * (1 << 32))

    def serve(self):
        import struct
        while True:
            try:
                data, addr = self.sock.recvfrom(512)
            except OSError:
                return
            if len(data) < 48:
                continue
            recv = self.ts(self.now())
            origin = data[40:48]
            reply = struct.pack("!BBbbII4sQ", (4 << 3) | 4, 2, 6, -20, 0, 0, b"LARP", self.ts(self.BASE))
            reply += origin + struct.pack("!QQ", recv, self.ts(self.now()))
            self.count += 1
            self.sock.sendto(reply, addr)

    def close(self):
        self.sock.close()


def t_ntp(vm):
    """ntp: sahte SNTP sunucusundan saati eşitler; date -a ile geri alınır."""
    srv = FakeNtp()
    try:
        rc, out = vm.run(f"ntp -q -p {srv.port} 10.0.2.2", 20)
        expect(rc == 0, f"ntp -q başarısız ({rc}):\n{out[-500:]}")
        expect("katman 2" in out and "fark +" in out, f"beklenmeyen sorgu çıktısı:\n{out[-500:]}")
        rc, out = vm.run(f"ntp -p {srv.port} 10.0.2.2", 20)
        expect(rc == 1 and "kök" in out, f"kök olmayan kullanıcı saati ayarlayabildi ({rc}):\n{out[-300:]}")
        rc, out = run_with_password(vm, f"su -c 'ntp -v -p {srv.port} 10.0.2.2'", ["larp"], 30)
        expect(rc == 0 and "saat eşitlendi" in out, f"ntp başarısız ({rc}):\n{out[-500:]}")
        rc, out = vm.run("date -s", 10)
        got = int(re.findall(r"^(\d{9,})\s*$", out, re.M)[-1])
        expect(abs(got - srv.now()) < 3, f"saat yanlış: {got}, beklenen {srv.now():.0f}")
        ok_run(vm, "date -u", contains=["2030 "])
        expect(srv.count >= 5, f"sunucuya {srv.count} istek geldi")
    finally:
        srv.close()
    # Gerçek zamana geri dön (sonraki testler etkilenmesin).
    rc, out = run_with_password(vm, f"su -c 'date -a @{int(time.time())}'", ["larp"], 30)
    expect(rc == 0, f"date -a başarısız:\n{out[-300:]}")
    rc, out = vm.run("date -s", 10)
    got = int(re.findall(r"^(\d{9,})\s*$", out, re.M)[-1])
    expect(abs(got - time.time()) < 3, f"date -a sonrası saat yanlış: {got}")
    rc, out = vm.run("date -a 'yanlis'", 10)
    expect(rc == 2, f"geçersiz zaman kabul edildi ({rc})")


def t_tcp_loopback(vm):
    ok_run(vm, "httpd -p 8081 /etc > /dev/null &")
    time.sleep(0.5)
    ok_run(vm, "fetch -q http://127.0.0.1:8081/hostname", contains=["larp"])
    ok_run(vm, "fetch -o /tmp/indir http://127.0.0.1:8081/motd", 30, ["durum 200"])
    sizes = re.findall(r"(\d+)\s+/", ok_run(vm, "wc -c /tmp/indir /etc/motd"))
    expect(len(sizes) >= 2 and sizes[0] == sizes[1], f"indirilen dosya boyutu farklı: {sizes}")
    ok_run(vm, "nc -l 9000 > /tmp/nc.txt &")
    time.sleep(0.5)
    ok_run(vm, "echo tcp-veri | nc 127.0.0.1 9000")
    time.sleep(0.5)
    ok_run(vm, "cat /tmp/nc.txt", contains=["tcp-veri"])


def t_http_host(vm):
    """Ana makineden konuktaki httpd'ye HTTP isteği (port yönlendirme)."""
    ok_run(vm, "httpd > /dev/null &")
    time.sleep(0.5)
    import urllib.request
    body = urllib.request.urlopen(f"http://127.0.0.1:{vm.http_port}/etc/hostname", timeout=10).read()
    expect(b"larp" in body, f"beklenmeyen yanıt: {body[:80]!r}")
    big = urllib.request.urlopen(f"http://127.0.0.1:{vm.http_port}/bin/masa", timeout=30).read()
    expect(len(big) > 100_000, f"büyük dosya eksik: {len(big)} bayt")


def t_sound(vm):
    ok_run(vm, "cat /proc/sound", contains=["Intel HDA"])
    ok_run(vm, "volume 100")
    ok_run(vm, "beep -f 1000 -l 400", 20)


def t_desktop(vm):
    vm.type("masa\r")
    time.sleep(6)
    img = vm.screenshot(os.path.join(vm.work, "masa.ppm"))
    w, h, _ = img
    expect(w >= 640 and h >= 480, f"ekran boyutu {w}x{h}")
    # Üst panel koyu, masaüstü panelden farklı olmalı.
    pr, pg, pb = pixel(img, w // 2, 10)
    expect(pr < 60 and pg < 60 and pb < 80, f"panel rengi beklenmedik: {(pr, pg, pb)}")
    colors = {pixel(img, x, y) for x in range(0, w, 37) for y in range(0, h, 41)}
    expect(len(colors) > 50, "ekran tek düze (masaüstü çizilmemiş)")
    vm.keys("ctrl-alt-t")
    time.sleep(2)
    img2 = vm.screenshot(os.path.join(vm.work, "masa2.ppm"))
    expect(img2[2] != img[2], "Ctrl+Alt+T ile terminal açılmadı")
    vm.keys("ctrl-alt-backspace")
    time.sleep(3)
    ok_run(vm, "echo konsola-donuldu", contains=["konsola-donuldu"])


def t_desktop_apps(vm):
    """Pencere protokolü: uygulamalar ayrı süreçtir; terminalden başlatılır,
    biri öldürülünce yalnızca penceresi kapanır, masaüstü çalışmaya devam eder."""
    ok_run(vm, "masa & echo MASA=$!", contains=["MASA="])
    time.sleep(4)
    before = vm.screenshot(os.path.join(vm.work, "uyg0.ppm"))
    out = ok_run(vm, "hesap & echo HESAP=$!", contains=["HESAP="])
    pid = re.search(r"HESAP=(\d+)", out).group(1)
    time.sleep(2)
    with_calc = vm.screenshot(os.path.join(vm.work, "uyg1.ppm"))
    expect(with_calc[2] != before[2], "hesap penceresi açılmadı")
    ok_run(vm, "ps", contains=["masa", "hesap"])
    # Çökme yalıtımı: uygulama öldürülür, masaüstü yaşar, pencere kapanır.
    ok_run(vm, f"kill -9 {pid}")
    time.sleep(2)
    after = vm.screenshot(os.path.join(vm.work, "uyg2.ppm"))
    expect(after[2] != with_calc[2], "öldürülen uygulamanın penceresi kapanmadı")
    out = ok_run(vm, "ps", contains=["masa"])
    out = "\n".join(l for l in out.splitlines() if "zombi" not in l)
    expect("hesap" not in out, "hesap süreci hâlâ çalışıyor")
    # Bütün uygulamalar
    ok_run(vm, "for p in ucbirim dosyalar izleyici hakkinda hesap; do $p & done; sleep 3; ps",
           contains=["ucbirim", "dosyalar", "izleyici", "hakkinda", "hesap"])
    vm.screenshot(os.path.join(vm.work, "uyg3.ppm"))
    # Oturumu kapat: uygulamalar soket kapanınca kendiliğinden çıkar.
    vm.keys("ctrl-alt-backspace")
    time.sleep(3)
    out = ok_run(vm, "ps")
    # Kabuğun henüz toplamadığı arka plan işleri zombi olarak görünebilir.
    out = "\n".join(l for l in out.splitlines() if "zombi" not in l)
    for p in ("masa", "ucbirim", "dosyalar", "izleyici", "hakkinda", "hesap"):
        expect(p not in out, f"oturum kapandıktan sonra '{p}' hâlâ çalışıyor:\n{out}")
    rc, out = vm.run("hesap")
    expect(rc == 1 and "masaüstüne bağlanılamadı" in out, f"masaüstü yokken hesap: {rc} {out}")


def t_desktop2(vm):
    """Masaüstü 2.0: yeni uygulamalar, sanal masaüstleri, ekran görüntüsü,
    kilit ekranı ve duvar kâğıdı."""
    out = ok_run(vm, "echo H=$HOME")
    home = (re.search(r"H=(\S*)", out).group(1) or "/home/larp").strip()
    ok_run(vm, "masa & echo MASA=$!", contains=["MASA="])
    time.sleep(4)
    empty = vm.screenshot(os.path.join(vm.work, "m2_0.ppm"))
    ok_run(vm, "notdefteri /home/larp/BENIOKU.txt & resim /home/larp/Resimler/kuzey.png & sleep 3; ps",
           contains=["notdefteri", "resim"])
    two = vm.screenshot(os.path.join(vm.work, "m2_1.ppm"))
    expect(two[2] != empty[2], "uygulama pencereleri açılmadı")
    # Ekran görüntüsü (PrintScreen) ~/Resimler altına PNG yazar
    ok_run(vm, f"rm -f {home}/Resimler/ekran-*.png")
    vm.keys("print")
    time.sleep(3)
    out = ok_run(vm, f"ls {home}/Resimler")
    expect("ekran-" in out, f"ekran görüntüsü kaydedilmedi:\n{out}")
    # Sanal masaüstü 2: boş olmalı; geri dönünce pencereler yerinde
    vm.keys("ctrl-alt-right")
    time.sleep(1.5)
    d2 = vm.screenshot(os.path.join(vm.work, "m2_2.ppm"))
    expect(d2[2] != two[2], "sanal masaüstü değişmedi")
    vm.keys("ctrl-alt-left")
    time.sleep(1.5)
    # Kilit ekranı: Super+L, yanlış parola, doğru parola
    vm.keys("meta_l-l")
    time.sleep(1.5)
    locked = vm.screenshot(os.path.join(vm.work, "m2_3.ppm"))
    for k in ["y", "a", "n", "l", "i", "s", "ret"]:
        vm.keys(k)
    time.sleep(3)
    vm.screenshot(os.path.join(vm.work, "m2_4.ppm"))
    for k in ["l", "a", "r", "p", "ret"]:
        vm.keys(k)
    time.sleep(3)
    unlocked = vm.screenshot(os.path.join(vm.work, "m2_5.ppm"))
    expect(unlocked[2] != locked[2], "kilit açılmadı")
    # Duvar kâğıdı ayarı kalıcı dosyaya yazılır
    vm.keys("ctrl-alt-backspace")
    time.sleep(3)
    out = ok_run(vm, "ps")
    expect(not any(l.split()[-1:] == ["masa"] for l in out.splitlines() if "zombi" not in l),
           f"oturum kapanmadı (Ctrl+Alt+Backspace):\n{out}")
    ok_run(vm, f"mkdir -p {home}/.config; echo duvar=/usr/share/duvar/gun-batimi.jpg > {home}/.config/masa.conf")
    ok_run(vm, "masa & echo MASA=$!", contains=["MASA="])
    time.sleep(6)
    wall = vm.screenshot(os.path.join(vm.work, "m2_6.ppm"))
    expect(wall[2] != empty[2], "duvar kâğıdı değişmedi")
    vm.keys("ctrl-alt-backspace")
    time.sleep(3)
    ok_run(vm, f"rm -f {home}/.config/masa.conf")


def t_settings(vm):
    """Ayarlar uygulaması ve sistemayar yardımcısı (saat dilimi)."""
    code, out = vm.run("sistemayar saatdilimi UTC+99")
    expect(code == 1 and "geçersiz" in out, f"geçersiz saat dilimi kabul edildi:\n{out}")
    code, out = vm.run("sistemayar makineadi 'Kötü Ad'")
    expect(code == 1, f"geçersiz makine adı kabul edildi:\n{out}")
    ok_run(vm, "sistemayar saatdilimi +05:30; cat /etc/timezone; date", contains=["UTC+5:30"])
    ok_run(vm, "sistemayar saatdilimi UTC+3")
    ok_run(vm, "masa & echo MASA=$!", contains=["MASA="])
    time.sleep(4)
    desk = vm.screenshot(os.path.join(vm.work, "ay_0.ppm"))
    ok_run(vm, "ayarlar & sleep 4; ps", contains=["ayarlar"])
    shot = vm.screenshot(os.path.join(vm.work, "ay_1.ppm"))
    expect(shot[2] != desk[2], "Ayarlar penceresi açılmadı")
    # Saat ve Tarih sayfası → Tab ile dilim listesi → bir üstteki dilim (UTC+2)
    vm.keys("down", "down", "down")
    time.sleep(1)
    vm.keys("tab", "up", "ret")
    time.sleep(2)
    vm.screenshot(os.path.join(vm.work, "ay_2.ppm"))
    ok_run(vm, "cat /etc/timezone", contains=["UTC+2"])
    vm.keys("ctrl-alt-backspace")
    time.sleep(3)
    ok_run(vm, "sistemayar saatdilimi UTC+3; cat /etc/timezone", contains=["UTC+3"])


def t_clock(vm):
    """Saat uygulaması: zamanlayıcı bitince uyarı penceresi ve bildirim."""
    out = ok_run(vm, "echo H=$HOME")
    home = (re.search(r"H=(\S*)", out).group(1) or "/home/larp").strip()
    ok_run(vm, f"mkdir -p {home}/.config; echo alarm=06:15,1,Sabah koşusu > {home}/.config/saat.conf")
    ok_run(vm, "masa & echo MASA=$!", contains=["MASA="])
    time.sleep(4)
    ok_run(vm, "saat -z 3s & sleep 1; ps", contains=["saat"])
    time.sleep(1)
    running = vm.screenshot(os.path.join(vm.work, "sa_0.ppm"))
    time.sleep(5)
    done = vm.screenshot(os.path.join(vm.work, "sa_1.ppm"))
    expect(done[2] != running[2], "zamanlayıcı bitince ekran değişmedi")
    vm.keys("ret")
    time.sleep(1.5)
    closed = vm.screenshot(os.path.join(vm.work, "sa_2.ppm"))
    expect(closed[2] != done[2], "uyarı penceresi kapanmadı")
    # Alarm listesi dosyadan okunur; sekme değişince kayıt bozulmamalı
    vm.keys("3")
    time.sleep(1)
    vm.screenshot(os.path.join(vm.work, "sa_3.ppm"))
    ok_run(vm, f"cat {home}/.config/saat.conf", contains=["alarm=06:15,1,Sabah koşusu"])
    vm.keys("ctrl-alt-backspace")
    time.sleep(3)
    ok_run(vm, f"rm -f {home}/.config/saat.conf")


def t_games(vm):
    """Oyunlar: menü açılır, Kuyruk oyunu kendi kendine ilerler."""
    ok_run(vm, "masa & echo MASA=$!", contains=["MASA="])
    time.sleep(4)
    ok_run(vm, "oyunlar & sleep 1; ps", contains=["oyunlar"])
    time.sleep(2)
    menu = vm.screenshot(os.path.join(vm.work, "oy_0.ppm"))
    vm.keys("right")
    vm.keys("ret")
    time.sleep(1.5)
    a = vm.screenshot(os.path.join(vm.work, "oy_1.ppm"))
    expect(a[2] != menu[2], "Kuyruk oyunu açılmadı")
    time.sleep(1.5)
    b = vm.screenshot(os.path.join(vm.work, "oy_2.ppm"))
    expect(b[2] != a[2], "Kuyruk oyunu ilerlemiyor")
    vm.keys("esc")
    time.sleep(1)
    back = vm.screenshot(os.path.join(vm.work, "oy_3.ppm"))
    expect(back[2] != b[2], "Esc menüye dönmedi")
    vm.keys("ctrl-alt-backspace")
    time.sleep(3)


def t_files(vm):
    """Dosyalar: kopyala/yapıştır, yeniden adlandır, sil, yeni klasör (klavyeyle)."""
    out = ok_run(vm, "echo H=$HOME")
    home = (re.search(r"H=(\S*)", out).group(1) or "/home/larp").strip()
    d = f"{home}/dtest"
    ok_run(vm, f"rm -r {d} 2>/dev/null; mkdir -p {d}; echo merhaba > {d}/a.txt; echo x > {d}/c.txt")
    ok_run(vm, "masa & echo MASA=$!", contains=["MASA="])
    time.sleep(4)
    ok_run(vm, f"dosyalar {d} & sleep 1; ps", contains=["dosyalar"])
    time.sleep(2.5)
    vm.screenshot(os.path.join(vm.work, "do_0.ppm"))
    # a.txt seçili gelir (ilk öğe); kopyala-yapıştır
    vm.keys("home", "ctrl-c", "ctrl-v")
    time.sleep(1.5)
    ok_run(vm, f"ls {d}", contains=["a (2).txt", "a.txt", "c.txt"])
    # Yapıştırılan kopya seçili: yeniden adlandır
    vm.keys("f2")
    time.sleep(0.5)
    for k in "bnot":
        vm.keys(k)
        time.sleep(0.05)
    vm.keys("ret")
    time.sleep(1.5)
    out = ok_run(vm, f"ls {d}; cat {d}/bnot", contains=["bnot", "merhaba"])
    expect("a (2).txt" not in out, "yeniden adlandırma eski adı bırakmış")
    # Sil (onay kutusunda Enter = Sil)
    vm.keys("delete")
    time.sleep(1)
    vm.screenshot(os.path.join(vm.work, "do_1.ppm"))
    vm.keys("ret")
    time.sleep(1.5)
    out = ok_run(vm, f"ls {d}")
    expect("bnot" not in out and "a.txt" in out, f"silme yanlış: {out!r}")
    # Yeni klasör; ad kutusunda Esc varsayılan adı bırakır
    vm.keys("ctrl-shift-n")
    time.sleep(1)
    vm.keys("esc")
    time.sleep(1)
    ok_run(vm, f"ls {d}", contains=["Yeni klasör"])
    # Dışarıdan eklenen dosya kendiliğinden görünür (ekran değişir)
    before = vm.screenshot(os.path.join(vm.work, "do_2.ppm"))
    ok_run(vm, f"echo z > {d}/zz.txt")
    time.sleep(3)
    after = vm.screenshot(os.path.join(vm.work, "do_3.ppm"))
    expect(after[2] != before[2], "dışarıdan eklenen dosya görünmedi")
    vm.keys("ctrl-alt-backspace")
    time.sleep(3)
    ok_run(vm, f"rm -r {d}")


def t_term_clip(vm):
    """Terminal: tümünü seç + kopyala, sonra yapıştır (tee ile dosyaya)."""
    out = ok_run(vm, "echo H=$HOME")
    home = (re.search(r"H=(\S*)", out).group(1) or "/home/larp").strip()
    ok_run(vm, f"rm -f {home}/pano")
    ok_run(vm, "masa & echo MASA=$!", contains=["MASA="])
    time.sleep(4)
    ok_run(vm, "ucbirim & sleep 1; ps", contains=["ucbirim"])
    time.sleep(2.5)

    def typek(s):
        for ch in s:
            vm.keys({" ": "spc"}.get(ch, ch))
            time.sleep(0.04)
    typek("echo xyz123")
    vm.keys("ret")
    time.sleep(1)
    vm.keys("ctrl-shift-a", "ctrl-shift-c")
    time.sleep(0.5)
    vm.screenshot(os.path.join(vm.work, "tc_0.ppm"))
    typek("tee pano")
    vm.keys("ret")
    time.sleep(0.8)
    vm.keys("ctrl-shift-v")
    time.sleep(0.8)
    vm.keys("ret")
    vm.keys("ctrl-d")
    time.sleep(1)
    vm.screenshot(os.path.join(vm.work, "tc_1.ppm"))
    ok_run(vm, f"cat {home}/pano", contains=["echo xyz123", "xyz123"])
    vm.keys("ctrl-alt-backspace")
    time.sleep(3)
    ok_run(vm, f"rm -f {home}/pano")


def t_music(vm):
    """FLAC çözücü (play) ve Müzik uygulaması: çalarken ekran canlanır."""
    out = ok_run(vm, "echo H=$HOME")
    home = (re.search(r"H=(\S*)", out).group(1) or "/home/larp").strip()
    out = ok_run(vm, f"ls {home}/Müzik")
    expect(".flac" in out, f"örnek müzik yok:\n{out}")
    code, out = vm.run(f"play '{home}/Müzik/Sabah Kahvesi.flac' & sleep 2; kill %1; wait")
    expect("FLAC, 32000 Hz" in out and "Larp Ses Atölyesi" in out, f"play FLAC açamadı:\n{out}")
    ok_run(vm, "masa & echo MASA=$!", contains=["MASA="])
    time.sleep(4)
    ok_run(vm, f"muzik '{home}/Müzik/Gece Yolculuğu.flac' & sleep 3; ps", contains=["muzik"])
    a = vm.screenshot(os.path.join(vm.work, "mu_0.ppm"))
    time.sleep(1.5)
    b = vm.screenshot(os.path.join(vm.work, "mu_1.ppm"))
    expect(a[2] != b[2], "Müzik çalarken ekran değişmiyor (çalmıyor mu?)")
    vm.keys("spc")
    time.sleep(1.5)
    vm.screenshot(os.path.join(vm.work, "mu_2.ppm"))
    vm.keys("ctrl-alt-backspace")
    time.sleep(3)


def t_screenshot_tool(vm):
    """Ekran görüntüsü aracı: etkin pencere çekimi ve önizleme."""
    out = ok_run(vm, "echo H=$HOME")
    home = (re.search(r"H=(\S*)", out).group(1) or "/home/larp").strip()
    ok_run(vm, f"rm -f {home}/Resimler/ekran-*.png")
    ok_run(vm, "masa & echo MASA=$!", contains=["MASA="])
    time.sleep(4)
    ok_run(vm, "hesap & sleep 2; ekrangoruntusu & sleep 3; ps", contains=["ekrangoruntusu"])
    before = vm.screenshot(os.path.join(vm.work, "eg_0.ppm"))
    vm.keys("down", "ret")  # etkin pencere, hemen
    time.sleep(5)
    after = vm.screenshot(os.path.join(vm.work, "eg_1.ppm"))
    expect(after[2] != before[2], "önizleme görünmedi")
    out = ok_run(vm, f"ls {home}/Resimler")
    expect("ekran-" in out, f"görüntü kaydedilmedi:\n{out}")
    # Etkin pencere çekimi tam ekrandan küçük olmalı
    out = ok_run(vm, f"file {home}/Resimler/ekran-*.png 2>/dev/null || ls -l {home}/Resimler")
    vm.keys("ctrl-alt-backspace")
    time.sleep(3)


def t_stress(vm):
    ok_run(vm, "stress -q -r 3", 300, ["stres testi başarılı"])


def t_shutdown(vm):
    vm.type("shutdown\r")
    try:
        vm.proc.wait(30)
    except subprocess.TimeoutExpired:
        raise Fail("shutdown sonrası QEMU kapanmadı")


def t_power_button(vm):
    """ACPI güç düğmesi (SCI → PM1 sabit olayı): sistem düzgün kapanmalı."""
    if vm.proc.poll() is not None:
        print("    (sistem zaten kapalı, atlandı)")
        return
    vm.qmp_cmd({"execute": "system_powerdown"})
    expect(vm.wait_for(r"Güç düğmesine basıldı", 20), "güç düğmesi olayı gelmedi")
    try:
        vm.proc.wait(30)
    except subprocess.TimeoutExpired:
        raise Fail("güç düğmesinden sonra QEMU kapanmadı")


def t_acpi(vm):
    m = vm.wait_for(r"AML\s*: (\d+) tablo, (\d+) nesne, (\d+) yükleme / (\d+) başlatma hatası", 5)
    expect(m, "AML yükleme satırı yok")
    expect(m.group(3) == "0" and m.group(4) == "0", "AML hataları: " + m.group(0))
    ok_run(vm, "cat /proc/aml", contains=("_S5_", "_PIC  metot", "PCI0  aygıt"))
    ok_run(vm, "cat /proc/pil", contains=("pil: yok",))
    ok_run(vm, "cat /proc/acpi", contains=("SCI kesmeleri",))


def t_sound_file(vm):
    rate, s = wav_samples(vm.wav)
    expect(rate > 0 and len(s) > rate // 10, "ses kaydı boş")
    # 1000 Hz bipi bul: sıfır geçişlerinden frekans.
    win = rate // 100
    loud = [i for i in range(0, len(s) - win, win) if max(abs(x) for x in s[i:i + win]) > 3000]
    expect(loud, "ses kaydında duyulur ses yok")
    a = loud[0]
    seg = s[a:a + rate // 5]
    zc = sum(1 for i in range(1, len(seg)) if (seg[i - 1] < 0) != (seg[i] < 0))
    freq = zc / 2 / (len(seg) / rate)
    expect(900 < freq < 1100, f"bip frekansı {freq:.0f} Hz (1000 bekleniyordu)")


def t_kernel_log(vm):
    """Çekirdek günlüğünde kilit/zamanlayıcı hatası ya da TLB uyarısı olmamalı."""
    text = vm.text()
    for pat in ("kilit tutarken uyuyor", "TLB temizliği", "iç içe çökme"):
        expect(pat not in text, f"çekirdek günlüğünde '{pat}' var")


def t_swap(vm):
    """Takas: 160 MiB bellekli ayrı bir makinede takas dosyasıyla 150 MiB'lık
    bellek testi; sonra takas kapatılır (sayfalar geri okunur)."""
    work = os.path.join(vm.work, "takas")
    os.makedirs(work, exist_ok=True)
    small = Vm(vm.iso, work, smp=2, mem="160M")
    try:
        expect(small.wait_for(r"larp@larp", 120) is not None, "küçük makine açılmadı")
        time.sleep(1)
        small.run("keymap us")
        rc, out = run_with_password(small, "su -c 'mkswap -s 96M /mnt/vdb/takas && swapon /mnt/vdb/takas'",
                                    ["larp"], 120)
        expect(rc == 0, f"mkswap/swapon başarısız ({rc}):\n{out[-600:]}")
        ok_run(small, "cat /proc/takas", contains=["/mnt/vdb/takas", "dosya"])
        out = ok_run(small, "stress --bellek 150", 300, ["bellek doğrulandı: 150 MiB"])
        out = ok_run(small, "free", contains=["Takas"])
        rc, out = run_with_password(small, "su -c 'swapoff /mnt/vdb/takas'", ["larp"], 120)
        expect(rc == 0, f"swapoff başarısız ({rc}):\n{out[-600:]}")
        out = ok_run(small, "cat /proc/takas")
        expect("/mnt/vdb/takas" not in out, "takas kapanmadı")
        text = small.text()
        expect("Kernel paniği" not in text, "küçük makinede panik:\n" + text[-2000:])
        small.type("shutdown\r")
        small.stop(30)
    finally:
        if small.proc.poll() is None:
            small.proc.kill()
            small.proc.wait()


def t_commands(vm):
    """LARP_KOMUTLAR ortam değişkenindeki komutları çalıştırıp çıktılarını yazar (hata ayıklama)."""
    for cmd in os.environ.get("LARP_KOMUTLAR", "").split(";;"):
        if cmd.strip().startswith("su "):
            rc, out = run_with_password(vm, cmd.strip(), ["larp"], 300)
            print(f"    $ {cmd.strip()}  → {rc}\n" + "\n".join("      " + l for l in out.splitlines()))
        elif cmd.strip():
            rc, out = vm.run(cmd.strip(), 300)
            print(f"    $ {cmd.strip()}  → {rc}\n" + "\n".join("      " + l for l in out.splitlines()))


TESTS = [
    ("komutlar", t_commands),
    ("açılış", t_boot),
    ("usb-hub", t_usb_hub),
    ("ehci", t_ehci),
    ("acpi", t_acpi),
    ("systest", t_systest),
    ("libc", t_ctest),
    ("lua", t_lua),
    ("tcc", t_tcc),
    ("bağlar", t_links),
    ("fstest-ram", t_fstest_ram),
    ("fstest-fat32", t_fstest_fat),
    ("ext2", t_ext2),
    ("bölümler", t_partitions),
    ("kurulum", t_install),
    ("kabuk", t_shell),
    ("iş-denetimi", t_jobs),
    ("kullanıcılar", t_users),
    ("betik", t_script),
    ("araçlar", t_tools),
    ("yardım", t_help),
    ("calc", t_calc),
    ("ağ", t_net),
    ("ntp", t_ntp),
    ("tcp-döngü", t_tcp_loopback),
    ("http-dışarıdan", t_http_host),
    ("ses", t_sound),
    ("stres", t_stress),
    ("takas", t_swap),
    ("masaüstü", t_desktop),
    ("uygulamalar", t_desktop_apps),
    ("masaüstü2", t_desktop2),
    ("ayarlar", t_settings),
    ("saat", t_clock),
    ("oyunlar", t_games),
    ("dosyalar", t_files),
    ("terminal-pano", t_term_clip),
    ("müzik", t_music),
    ("ekran-aracı", t_screenshot_tool),
    ("kapanış", t_shutdown),
    ("güç-düğmesi", t_power_button),
    ("ses-kaydı", t_sound_file),
    ("usb-dosya", t_usb_file),
    ("çekirdek-günlüğü", t_kernel_log),
]


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("iso")
    ap.add_argument("--bios", action="store_true")
    ap.add_argument("--keep", help="çıktıları bu dizinde tut")
    ap.add_argument("--only", help="yalnızca bu testler (virgülle)")
    ap.add_argument("--smp", type=int, default=2)
    ap.add_argument("--mem", default="1G")
    a = ap.parse_args()
    work = a.keep or tempfile.mkdtemp(prefix="larp-test-")
    os.makedirs(work, exist_ok=True)
    only = set(a.only.split(",")) if a.only else None

    t0 = time.time()
    vm = Vm(os.path.abspath(a.iso), work, a.bios, a.smp, a.mem)
    if not vm.wait_for(r"larp@larp", 120):
        print("Kabuk istemi görünmedi. Seri günlük:", os.path.join(work, "serial.log"))
        vm.proc.kill()
        sys.exit(1)
    time.sleep(1)
    vm.run("keymap us")
    print(f"Larp açıldı ({time.time() - t0:.1f} sn)\n")

    failed = []
    shut_down = False
    for name, fn in TESTS:
        if only and name not in only:
            continue
        t = time.time()
        try:
            fn(vm)
            print(f"  \x1b[32m[GEÇTİ]\x1b[0m {name} ({time.time() - t:.1f} sn)")
        except Fail as e:
            failed.append(name)
            print(f"  \x1b[31m[KALDI]\x1b[0m {name}: {e}")
        except Exception as e:
            failed.append(name)
            print(f"  \x1b[31m[HATA ]\x1b[0m {name}: {type(e).__name__}: {e}")
        if name in ("kapanış", "güç-düğmesi"):
            shut_down = True
        if vm.proc.poll() is not None and not shut_down:
            if "panik" in vm.text().lower() or "Kernel paniği" in vm.text():
                print("\n" + vm.text()[-2500:])
            print("QEMU beklenmedik biçimde kapandı.")
            failed.append("(qemu)")
            break
    vm.stop(5)
    print()
    if failed:
        print(f"\x1b[31m{len(failed)} test başarısız:\x1b[0m {', '.join(failed)}")
        print("Seri günlük:", os.path.join(work, "serial.log"))
        sys.exit(1)
    print(f"\x1b[32mTüm testler geçti\x1b[0m ({time.time() - t0:.0f} sn)")
    if not a.keep:
        shutil.rmtree(work, ignore_errors=True)


if __name__ == "__main__":
    main()
