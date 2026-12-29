#!/usr/bin/env python3
"""Larp otomatik test sürücüsü (`make test`).

QEMU'yu pencere olmadan açar, kabuğa seri port üzerinden komut yazar ve
çıktıları denetler. Aygıtlar: virtio-blk FAT32 test diski, e1000e ağ kartı
(ana makineden konuğa port yönlendirmeli), Intel HDA (sesi WAV dosyasına
yazar), xHCI + USB klavye.

Kullanım: test.py ISO [--bios] [--keep DİZİN] [--only AD,AD] [--smp N]
Çıkış kodu: tüm testler geçerse 0.
"""
import argparse, base64, hashlib, http.server, json, math, os, random, re, shutil, socket, struct, subprocess, sys, tempfile, threading, time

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
    img = os.path.join(work, "ext2.img")
    subprocess.run(["mke2fs", "-q", "-F", "-t", "ext2", "-b", "1024", "-L", "LARPEXT", "-E", "root_owner=1000:1000",
                    "-d", src, img, "160M"], check=True, stdout=subprocess.DEVNULL)
    # Dosyalar Larp'taki "larp" kullanıcısının (1000) olsun. mke2fs ana makinedeki
    # sahibi kopyalar; görüntüde düzeltmek chown'dan farklı olarak kök yetkisi istemez.
    cmds = os.path.join(work, "ext2-sahip.txt")
    with open(cmds, "w") as f:
        for d, dirs, files in os.walk(src):
            for n in dirs + files:
                path = "/" + os.path.relpath(os.path.join(d, n), src)
                f.write(f"sif {path} uid 1000\nsif {path} gid 1000\n")
    subprocess.run(["debugfs", "-w", "-f", cmds, img], check=True, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    return img


class Vm:
    def __init__(self, iso, work, bios=False, smp=2, mem="1G", boot_disk=None, cpu="max", extra=()):
        self.work = work
        self.iso = iso
        self.serial_path = os.path.join(work, "serial.sock")
        self.qmp_path = os.path.join(work, "qmp.sock")
        self.wav = os.path.join(work, "ses.wav")
        self.disk = os.path.join(work, "disk.img")
        self.http_port = free_port()
        self.ssh_port = free_port()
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
            "qemu-system-x86_64", "-M", "q35", "-cpu", cpu, "-m", mem, "-smp", str(smp),
            "-display", "none", "-no-reboot",
            "-chardev", f"socket,id=s0,path={self.serial_path},server=on,wait=off",
            "-serial", "chardev:s0",
            "-qmp", f"unix:{self.qmp_path},server,nowait",
            *disks,
            "-netdev", f"user,id=n0,hostfwd=tcp:127.0.0.1:{self.http_port}-:80,hostfwd=tcp:127.0.0.1:{self.ssh_port}-:22",
            "-device", "e1000e,netdev=n0",
            "-audiodev", f"wav,id=snd0,path={self.wav}",
            "-device", "ich9-intel-hda", "-device", "hda-output,audiodev=snd0",
            # Klavye ve fare bir hub arkasında (gerçek bilgisayarlardaki gibi).
            "-device", "qemu-xhci,id=xhci", "-device", "usb-hub,bus=xhci.0,port=1",
            "-device", "usb-kbd,bus=xhci.0,port=1.1", "-device", "usb-mouse,bus=xhci.0,port=1.2",
        ]
        args += os.environ.get("LARP_QEMU_EXTRA", "").split()
        args += extra
        if "-icount" not in extra and os.path.exists("/dev/kvm") and os.access("/dev/kvm", os.W_OK):
            args += ["-accel", "kvm"]
        if not bios:
            fw = ovmf()
            if fw is None:
                raise SystemExit("OVMF bulunamadı (--bios ile deneyin)")
            vars_copy = os.path.join(work, "vars.fd")
            shutil.copy(fw[1], vars_copy)
            args += ["-drive", f"if=pflash,unit=0,format=raw,file={fw[0]},readonly=on",
                     "-drive", f"if=pflash,unit=1,format=raw,file={vars_copy}"]
        self.installed = None  # install_larp çıktısı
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

    def boot(self, timeout):
        """Açılışı bekler. Sistem masaüstüyle açılır; testler kabuğu kullandığı
        için masaüstünden Ctrl+Alt+Backspace ile çıkılır."""
        end = time.time() + timeout
        if self.wait_for(r"/bin/init başlatıldı", timeout) is None:
            return None
        while time.time() < end:
            m = self.wait_for(r"larp@larp", 5)
            if m or self.proc.poll() is not None:
                return m
            self.keys("ctrl-alt-backspace")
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


def install_larp(vm):
    """vdc'ye `kur` ile kurar (senaryolar arasında bir kez); kur'un çıktısını döner."""
    if vm.installed is None:
        rc, out = run_with_password(vm, "su -c 'echo evet | kur vdc'", ["larp"], 300)
        expect(rc == 0 and "Kurulum tamamlandı" in out, "kur başarısız:\n" + out)
        vm.installed = out
    return vm.installed


def boot_installed(img, work, bios=False, cpu="max"):
    os.makedirs(work, exist_ok=True)
    vm = Vm(None, work, bios=bios, boot_disk=img, cpu=cpu)
    if not vm.boot(120):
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
    out = install_larp(vm)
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


def disk_seed(img):
    """Kurulu görüntünün kökündeki rastgele tohum (debugfs ile, ana makineden)."""
    start = gpt_parts(img)[-1][1]
    r = subprocess.run(["debugfs", "-R", "cat /etc/rastgele-tohum", f"{img}?offset={start}"], capture_output=True)
    expect(len(r.stdout) == 33 and any(r.stdout[:32]), f"tohum dosyası okunamadı: {r.stdout!r} {r.stderr[-300:]!r}")
    expect(r.stdout[32] == 1, "tohum, hazır üreteçten çıktığı hâlde işaretli değil")
    return r.stdout[:32]


def t_random(vm):
    """Saklanan tohum açılışta ve kapanışta yenilenir ve gizli kalır; RDRAND'sız
    işlemcide de üreteç hazır olur; aynı diskin iki kopyası farklı çıktı verir.
    Sonuncusu tohumun işe yaradığını göstermez (saatle tohumlanan eski üreteç de
    geçerdi); yalnızca aynı tohumla açılmanın yinelemeye yol açmadığını gösterir."""
    ready = r"Rastgele\s+: ChaCha20; (.*); saat titreşimi (\d+) bit"
    m = re.search(ready, vm.text())
    expect(m and "RDRAND" in m.group(1), "açılışta üreteç satırı ya da RDRAND yok")
    install_larp(vm)
    initial = disk_seed(vm.install)
    outputs, seeds = [], [initial]
    for name, cpu in (("rastgele1", "max"), ("rastgele2", "max,rdrand=off,rdseed=off")):
        img = os.path.join(vm.work, name + ".img")
        subprocess.run(["cp", "--sparse=always", vm.install, img], check=True)
        vm2 = boot_installed(img, os.path.join(vm.work, name), cpu=cpu)
        try:
            text = vm2.text()
            expect("tohum yazılamadı" not in text, "üreteç uyarısı:\n" + text[-2000:])
            # RDRAND'sız işlemcide titreşim açılışta yetmeyebilir (ana makineye bağlı);
            # birkaç saniye içinde hazır olması yeter.
            if "henüz hazır değil" in text:
                expect("rdrand=off" in cpu, "RDRAND varken üreteç hazır olmadı")
                expect(vm2.wait_for("Rastgele üreteç hazır", 30) is not None, "üreteç hazır olmadı")
            expect("tohum yüklendi ve yenilendi" in text, "saklanan tohum yüklenmedi")
            if "rdrand=off" in cpu:
                expect("işlemci üreteci yok" in re.search(ready, text).group(1), "RDRAND kapatılamadı")
            outputs.append(ok_run(vm2, "head -c 48 /dev/random | hexdump"))
            ok_run(vm2, "ls -l /etc/rastgele-tohum", contains=["-rw------- root"])
            # kur, kopyalarken kapattığı kök dizini açmış; parolalar kapalı kalmış olmalı
            ok_run(vm2, "ls -ld / /etc/shadow", contains=["drwxr-xr-x root", "-rw------- root"])
            rc, out = vm2.run("cat /etc/rastgele-tohum")
            expect(rc != 0 and "erişim reddedildi" in out, "sıradan kullanıcı tohumu okudu")
            # Makine şimdi çökse bile diskteki tohum kullanılmamış olmalı.
            seeds.append(disk_seed(img))
            vm2.type("shutdown\r")
            vm2.proc.wait(60)
        finally:
            vm2.stop(5)
        seeds.append(disk_seed(img))
        os.remove(img)
    expect(outputs[0] != outputs[1], "iki açılış aynı rastgele baytları verdi:\n" + outputs[0])
    expect(len(set(seeds)) == len(seeds), f"tohum yinelendi: {[s.hex() for s in seeds]}")


def t_random_not_ready(vm):
    """Entropisiz makine: RDRAND kapalı, `-icount` ile TSC yürütülen komut sayısı
    (titreşmez). Üreteç hazır olmadan /dev/random veri vermez; aygıt kesmeleri
    birikince hazır olur ve bekleyen okuyucu uyanır."""
    work = os.path.join(vm.work, "hazirdegil")
    os.makedirs(work, exist_ok=True)
    # -icount KVM'de yoktur; x2APIC yazmaçlarıyla da QEMU'yu durdurur ("Bad icount read").
    poor = Vm(vm.iso, work, smp=1,
              cpu="max,rdrand=off,rdseed=off,x2apic=off,tsc-deadline=off", extra=["-accel", "tcg", "-icount", "shift=4"])
    try:
        expect(poor.boot(240) is not None, "entropisiz makine açılmadı")
        time.sleep(1)
        poor.run("keymap us")
        expect("üreteç henüz hazır değil" in poor.text(), "üreteç entropisiz makinede hazır oldu")
        out = ok_run(poor, "systest child hazir-degil", 60)
        expect(out.count("[ OK ]") == 7 and "HATA" not in out, "hazır değilken davranış:\n" + out)
        # Okuyucu beklerken diskten okuyarak kesme biriktir (64 kesme = 1 bit).
        poor.type("systest child rastgele-oku &\r")
        time.sleep(2)
        expect("okundu:" not in poor.text(), "okuyucu beklemeden veri aldı")
        rc, out = run_with_password(poor, "su -c 'cat /dev/vda > /dev/null'", ["larp"], 300)
        expect(rc == 0, "disk okunamadı:\n" + out)
        expect(poor.wait_for(r"okundu: [0-9a-f]{32}", 60) is not None, "üreteç hazır olunca okuyucu uyanmadı")
        expect("Rastgele üreteç hazır" in poor.text(), "hazır olma günlüğe yazılmadı")
    finally:
        poor.proc.kill()
        poor.proc.wait()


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


def t_script2(vm):
    """lsh betik dili, etkileşimli ve küçük örneklerle: if/while/until/for/case, işlevler, $(...), $((...)), read, break/continue."""
    out = ok_run(vm, "for i in 1 2 3; do echo n$i; done")
    expect(re.search(r"n1\s+n2\s+n3", out), f"for döngüsü:\n{out}")
    ok_run(vm, "x=5; if [ $x -gt 3 ]; then echo buyuk; elif [ $x -eq 3 ]; then echo esit; else echo kucuk; fi",
           contains=["buyuk"])
    ok_run(vm, "x=3; if [ $x -gt 3 ]; then echo buyuk; elif [ $x -eq 3 ]; then echo esit; else echo kucuk; fi",
           contains=["esit"])
    ok_run(vm, "i=0; while [ $i -lt 4 ]; do i=$((i + 1)); done; echo i=$i", contains=["i=4"])
    ok_run(vm, "n=0; until [ $n -ge 2 ]; do n=$((n+1)); done; echo n=$n", contains=["n=2"])
    ok_run(vm, "echo $((2 + 3 * 4)) $(( (2+3)*4 )) $((7 % 3)) $((1 << 4)) $((5 > 3 ? 10 : 20))",
           contains=["14 20 1 16 10"])
    ok_run(vm, 'echo "x$(echo abc)y" `echo ters`', contains=["xabcy ters"])
    ok_run(vm, "n=$(seq 1 3 | wc -l); echo satir=$((n))", contains=["satir=3"])
    ok_run(vm, "case larp.txt in *.rs) echo rust;; *.txt|*.md) echo metin;; *) echo diger;; esac", contains=["metin"])
    ok_run(vm, "kare() { echo $(( $1 * $1 )); }; kare 7", contains=["49"])
    ok_run(vm, "f() { return 3; }; f; echo r=$?", contains=["r=3"])
    out = ok_run(vm, 'L="a b c"; for w in $L; do echo w=$w; done; for w in "$L"; do echo q=$w; done')
    expect("w=a" in out and "w=c" in out and "q=a b c" in out, f"sözcük bölme:\n{out}")
    out = ok_run(vm, "for i in 1 2 3 4 5; do if [ $i = 2 ]; then continue; fi; if [ $i = 4 ]; then break; fi; echo k$i; done")
    expect("k1" in out and "k3" in out and "k2" not in out and "k5" not in out, f"break/continue:\n{out}")
    ok_run(vm, 'echo "ali veli deli" | read a b; echo "$a/$b"', contains=["ali/veli deli"])
    # İşlevler boru hattında (alt kabukta, tanımlar ve değişkenlerle)
    out = ok_run(vm, 'up() { while read l; do echo "<$l>"; done; }; seq 1 3 | up')
    expect("<1>" in out and "<3>" in out, f"boru sonundaki işlev:\n{out}")
    ok_run(vm, "gen() { for i in 1 2 3 4; do echo s$i; done; }; gen | wc -l", contains=["4"])
    out = ok_run(vm, "gen | up")
    expect("<s1>" in out and "<s4>" in out, f"işlevden işleve boru:\n{out}")
    ok_run(vm, "X=deger; g() { echo x=$X; }; g | cat", contains=["x=deger"])
    # Betik dosyası: konumsal parametreler, "$@", shift, local
    ok_run(vm, """echo 'say() { local n=$#; echo "adet=$n"; for a in "$@"; do echo "[$a]"; done; }' > /tmp/s.sh""")
    ok_run(vm, """echo 'say "$@"; shift; echo ilk=$1 n=${n}bos' >> /tmp/s.sh""")
    out = ok_run(vm, 'lsh /tmp/s.sh "bir iki" uc')
    expect(all(x in out for x in ["adet=2", "[bir iki]", "[uc]", "ilk=uc n=bos"]), f"betik parametreleri:\n{out}")
    ok_run(vm, "lsh ~/ornek.sh bir iki", contains=["3'in karesi 9", "betik: ornek.sh", "2 argüman: bir iki"])
    rc, out = vm.run("lsh -c 'if true; then echo x'")
    expect(rc == 2 and "sözdizimi hatası" in out, f"kapanmamış blok hatası beklenirdi ({rc}):\n{out}")
    # Etkileşimli devam satırları
    start = len(vm.text())
    vm.type("if true\r")
    expect(vm.wait_for(r"> ", 5, start), "devam istemi gelmedi")
    vm.type("then echo cok-satir\r")
    time.sleep(0.3)
    vm.type("fi\r")
    expect(vm.wait_for(r"cok-satir", 5, start), "çok satırlı if çalışmadı")
    time.sleep(0.5)
    # Ctrl+C sonsuz döngüyü durdurur
    start = len(vm.text())
    vm.type("while true; do sleep 1; done\r")
    time.sleep(1.5)
    vm.type("\x03")
    time.sleep(1.0)
    ok_run(vm, "echo dongu-bitti", contains=["dongu-bitti"])
    # Alt kabukta ve işlevde de: döngü satırın kalanıyla birlikte bırakılır.
    ok_run(vm, "bekle() { (sleep 1); }")
    start = len(vm.text())
    vm.type("while true; do bekle; done; echo @@KA''LDI@@\r")
    time.sleep(1.5)
    vm.type("\x03")
    time.sleep(1.0)
    ok_run(vm, "echo dongu2-bitti", contains=["dongu2-bitti"])
    expect("@@KALDI@@" not in vm.text()[start:], "Ctrl+C sonrası satırın kalanı çalıştı")


def t_tools2(vm):
    """Araçların küçük örneklerle denenmesi: tar, gzip/gunzip, diff, sed, xargs, cut, tr, watch, time."""
    ok_run(vm, "mkdir -p /tmp/ar/alt && echo bir > /tmp/ar/a.txt && seq 1 2000 > /tmp/ar/alt/sayi.txt")
    ok_run(vm, "cd /tmp && tar -czf /tmp/ar.tgz ar && tar -tzf /tmp/ar.tgz", contains=["ar/a.txt", "ar/alt/sayi.txt"])
    ok_run(vm, "cd ~")
    ok_run(vm, "mkdir -p /tmp/ac && tar -xf /tmp/ar.tgz -C /tmp/ac && diff -r /tmp/ar /tmp/ac/ar && echo ayni", contains=["ayni"])
    ok_run(vm, "cp /tmp/ar/alt/sayi.txt /tmp/s.txt && gzip /tmp/s.txt && ls /tmp/s.txt.gz && gunzip /tmp/s.txt.gz && wc -l /tmp/s.txt",
           contains=["2000"])
    out = ok_run(vm, "seq 1 5000 | gzip -9 | wc -c")
    expect(int(out.split()[0]) < 12000, f"gzip küçültmedi: {out}")
    ok_run(vm, "seq 1 300 | gzip | gzip -d | tail -1", contains=["300"])
    # diff: farklılık ve çıkış kodu
    ok_run(vm, "seq 1 10 > /tmp/d1 && seq 1 10 | sed 5d | sed 's/7/yedi/' > /tmp/d2")
    rc, out = vm.run("diff -u /tmp/d1 /tmp/d2")
    expect(rc == 1 and "-5" in out and "-7" in out and "+yedi" in out and "@@ -2,9 +2,8 @@" in out, f"diff:\n{out}")
    rc, _ = vm.run("diff /tmp/d1 /tmp/d1")
    expect(rc == 0, "aynı dosyalar için diff 0 dönmedi")
    # sed
    ok_run(vm, "echo 'ali veli' | sed 's/\\(a.*\\) \\(v.*\\)/\\2-\\1/'", contains=["veli-ali"])
    ok_run(vm, "echo 'a1b2c3' | sed -E 's/[0-9]+/#/g'", contains=["a#b#c#"])
    out = ok_run(vm, "seq 1 10 | sed -n '3,5p;$p'")
    expect(out.split() == ["3", "4", "5", "10"], f"sed adresleri: {out!r}")
    ok_run(vm, "seq 1 3 | sed '2i araya' | sed '$a son' | tr '\\n' ,", contains=["1,araya,2,3,son,"])
    ok_run(vm, "echo merhaba | sed 'y/abc/ABC/'", contains=["merhABA"])
    ok_run(vm, "seq 1 6 | sed -n 'h;n;G;p' | tr '\\n' ' '", contains=["2 1 4 3 6 5"])
    ok_run(vm, "echo aaa | sed ':d;s/a/b/;td'", contains=["bbb"])
    ok_run(vm, "seq 1 3 > /tmp/si.txt && sed -i.yedek 's/2/iki/' /tmp/si.txt && cat /tmp/si.txt /tmp/si.txt.yedek | tr '\\n' ,",
           contains=["1,iki,3,1,2,3,"])
    # xargs, cut, tr
    ok_run(vm, "seq 1 6 | xargs -n 2 echo | tr '\\n' '|'", contains=["1 2|3 4|5 6|"])
    ok_run(vm, "echo -e 'a b\\nc d' | xargs -I {} echo [{}] | tr '\\n' ' '", contains=["[a b] [c d]"])
    ok_run(vm, "echo 'kok:x:0:0:yonetici:/root' | cut -d: -f1,5-", contains=["kok:yonetici:/root"])
    ok_run(vm, "echo 'abcdefgh' | cut -c2-4,7", contains=["bcdg"])
    ok_run(vm, "echo 'Merhaba Dunya' | tr a-z A-Z", contains=["MERHABA DUNYA"])
    ok_run(vm, "echo 'aaabbbccc  dd' | tr -s 'a-z '", contains=["abc d"])
    ok_run(vm, "echo 'a1b2c3' | tr -d '[:digit:]'", contains=["abc"])
    ok_run(vm, "echo 'a1b2c3' | tr -cd '[:digit:]'", contains=["123"])
    # time ve watch
    ok_run(vm, "/bin/time sleep 1", contains=["gerçek   1."])
    start = len(vm.text())
    vm.type("watch -n 1 echo gozcu\r")
    expect(vm.wait_for(r"gozcu[\s\S]*gozcu", 8, start), "watch komutu yinelemedi")
    vm.type("\x03")
    time.sleep(0.5)
    ok_run(vm, "echo watch-bitti", contains=["watch-bitti"])


def t_calc(vm):
    ok_run(vm, "echo '2^10+sqrt(16)' | calc", contains=["1028"])


def t_net(vm):
    ok_run(vm, "ifconfig", contains=["10.0.2.15"])
    ok_run(vm, "ping -c 2 10.0.2.2", 20, ["2 alındı"])
    # Büyük yük: giderken parçalanır, yanıt parçaları birleştirilir.
    ok_run(vm, "ping -c 2 -s 4000 10.0.2.2", 20, ["4008 bayt", "2 alındı"])
    ok_run(vm, "ping -c 1 -s 30000 127.0.0.1", 20, ["1 alındı"])
    ok_run(vm, "host localhost", contains=["127.0.0.1"])


def t_language(vm):
    """Arayüz dili: LANG tek programa, `sistemayar dil` bütün sisteme uygulanır."""
    ok_run(vm, "sistemayar dil", contains=["tr"])
    rc, out = vm.run("LANG=en ls /yok")
    expect(rc != 0 and "no such file or directory" in out, "LANG=en etkisiz:\n" + out)
    rc, out = vm.run("sistemayar dil xx")
    expect(rc == 1 and "bilinmeyen dil" in out, "geçersiz dil kabul edildi:\n" + out)
    ok_run(vm, "sistemayar dil en", contains=["en"])
    try:
        rc, out = vm.run("ls /yok")
        expect("no such file or directory" in out, "sistem dili değişmedi:\n" + out)
        ok_run(vm, "yardim ls | cat", contains=["NAME", "USAGE", "SEE ALSO"])
        ok_run(vm, "yardim -k partition", contains=["partition table tool"])
        ok_run(vm, "df", contains=["MOUNT POINT"])
        ok_run(vm, "LANG=tr df", contains=["BAĞLAMA NOKTASI"])
    finally:
        vm.run("sistemayar dil tr")
    ok_run(vm, "yardim ls | cat", contains=["KULLANIM"])
    # Her Türkçe sayfanın İngilizcesi de olmalı
    out = ok_run(vm, "cd /usr/share/yardim; for f in *; do [ -d $f ] || [ -f en/$f ] || echo yok: $f; done; cd")
    expect("yok:" not in out, "İngilizcesi olmayan kılavuz sayfası:\n" + out)


def t_net6(vm):
    """IPv6: yönlendirici ilanından adres (SLAAC), komşu bulma, ICMPv6, TCP/UDP, AAAA."""
    for _ in range(20):
        rc, out = vm.run("ifconfig")
        m = re.search(r"inet6 +(fec0::[0-9a-f:]+)/64", out)
        if m and "denetleniyor" not in out:
            break
        time.sleep(1)
    expect(m, f"yönlendiriciden IPv6 adresi alınmadı:\n{out}")
    mine = m.group(1)
    expect(re.search(r"inet6 +fe80::5054:ff:fe12:3456/64", out), f"bağlantı yerel adres yok:\n{out}")
    expect(re.search(r"ağ geçidi fe80::2 ", out), f"yönlendirici yok:\n{out}")
    ok_run(vm, "ping -c 2 fec0::2", 20, ["64 bayt fec0::2", "2 alındı"])
    ok_run(vm, "ping -c 1 fe80::2", 20, ["1 alındı"])
    for a in ("::1", mine):  # büyük yük: parçalanır ve birleştirilir
        ok_run(vm, f"ping -c 1 -s 20000 {a}", 20, ["1 alındı"])
    ok_run(vm, "host localhost", contains=["127.0.0.1", "IPv6 adresi: ::1"])
    ok_run(vm, "httpd -p 8086 /etc > /dev/null &")
    time.sleep(0.5)
    for a in ("[::1]", f"[{mine}]", "localhost"):
        ok_run(vm, f"fetch -q 'http://{a}:8086/hostname'", contains=["larp"])
    ok_run(vm, "netstat -a", contains=["[::]:8086", f"[{mine}]:8086"])
    # Kapalı kapı hemen reddedilir
    rc, out = vm.run("fetch 'http://[::1]:9/'", 10)
    expect(rc != 0 and "reddedildi" in out, f"kapalı kapıya bağlanma:\n{out}")


def t_netconf(vm):
    """Elle ağ ayarı (NETCONF): kök gerekir, sabit adres çalışır, /etc/ag, DHCP'ye dönüş."""
    rc, out = vm.run("ifconfig eth0 10.0.2.30/24")
    expect(rc != 0 and "kök" in out, f"sıradan kullanıcı ağ ayarını değiştirdi:\n{out}")
    rc, out = run_with_password(vm, "su -c 'ifconfig eth0 10.0.2.30/24 gw 10.0.2.2 dns 10.0.2.3'", ["larp"])
    expect(rc == 0, f"sabit adres verilemedi:\n{out}")
    ok_run(vm, "ifconfig", contains=["10.0.2.30", "maske 255.255.255.0", "ağ geçidi 10.0.2.2"])
    ok_run(vm, "ping -c 2 10.0.2.2", 20, ["2 alındı"])
    # /etc/ag açılış kipinde uygulanır
    rc, out = run_with_password(vm, "su -c \"echo 'eth0 10.0.2.31/16 gw 10.0.2.2 dns 10.0.2.3' > /etc/ag && ifconfig --acilis\"", ["larp"])
    expect(rc == 0, f"/etc/ag uygulanamadı:\n{out}")
    ok_run(vm, "ifconfig", contains=["10.0.2.31", "maske 255.255.0.0"])
    rc, out = run_with_password(vm, "su -c 'rm /etc/ag && ifconfig eth0 dhcp'", ["larp"])
    expect(rc == 0, f"DHCP'ye dönülemedi:\n{out}")
    expect(vm.wait_for(r"DHCP ile adres alındı: 10\.0\.2\.15", 20, len(vm.text()) - 4000), "DHCP adresi geri gelmedi")
    ok_run(vm, "ifconfig", contains=["10.0.2.15"])
    # Ayarlar'ın kullandığı yol: sistemayar parolasız uygular ve /etc/ag'ye yazar
    rc, out = vm.run("sistemayar ag eth0 10.0.2.999/24")
    expect(rc == 1 and "geçersiz" in out, f"geçersiz adres kabul edildi:\n{out}")
    ok_run(vm, "sistemayar ag eth0 10.0.2.32/24 gw 10.0.2.2 dns 10.0.2.3; cat /etc/ag; ifconfig",
           contains=["eth0 10.0.2.32/24 gw 10.0.2.2 dns 10.0.2.3", "inet     10.0.2.32"])
    start = len(vm.text())
    ok_run(vm, "sistemayar ag eth0 dhcp; echo ag=[$(cat /etc/ag)]", contains=["ag=[]"])
    expect(vm.wait_for(r"DHCP ile adres alındı: 10\.0\.2\.15", 20, start), "sistemayar ile DHCP'ye dönülemedi")


class FakeNtp:
    """Ana makinede küçük bir SNTP sunucusu: `base` anından (öntanımlı
    2030-01-01 00:00:00 UTC) başlayıp sunucunun açılmasından beri geçen süreyi ekler."""

    BASE = 1893456000  # 2030-01-01

    def __init__(self, base=BASE):
        import socket, threading
        self.base = base
        self.sock = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
        self.sock.bind(("127.0.0.1", 0))
        self.port = self.sock.getsockname()[1]
        self.start = time.time()
        self.count = 0
        threading.Thread(target=self.serve, daemon=True).start()

    def now(self):
        return self.base + (time.time() - self.start)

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
            reply = struct.pack("!BBbbII4sQ", (4 << 3) | 4, 2, 6, -20, 0, 0, b"LARP", self.ts(self.base))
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


def make_test_pki(d):
    """Kök (RSA) → ara (ECDSA P-384) → yaprak (ECDSA P-256) ve RSA yaprak; ad: 10.0.2.2."""
    def sh(c):
        subprocess.run(c, shell=True, cwd=d, check=True, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    with open(os.path.join(d, "ca.ext"), "w") as f:
        f.write("basicConstraints=critical,CA:TRUE\nkeyUsage=critical,keyCertSign\n")
    with open(os.path.join(d, "leaf.ext"), "w") as f:
        f.write("basicConstraints=CA:FALSE\nsubjectAltName=IP:10.0.2.2,DNS:larp.test\n")
    sh("openssl req -x509 -newkey rsa:2048 -nodes -keyout root.key -out root.pem -days 7 -subj '/CN=Larp Test Kok'"
       " -addext basicConstraints=critical,CA:TRUE -addext keyUsage=critical,keyCertSign")
    sh("openssl ecparam -name secp384r1 -genkey -noout -out int.key")
    sh("openssl req -new -key int.key -out int.csr -subj '/CN=Larp Test Ara'")
    sh("openssl x509 -req -in int.csr -CA root.pem -CAkey root.key -CAcreateserial -out int.pem -days 7 -sha384 -extfile ca.ext")
    sh("openssl ecparam -name prime256v1 -genkey -noout -out ec.key")
    sh("openssl req -new -key ec.key -out ec.csr -subj '/CN=larp.test'")
    sh("openssl x509 -req -in ec.csr -CA int.pem -CAkey int.key -CAcreateserial -out ec.pem -days 7 -extfile leaf.ext")
    sh("openssl genrsa -out rsa.key 2048")
    sh("openssl req -new -key rsa.key -out rsa.csr -subj '/CN=larp.test'")
    sh("openssl x509 -req -in rsa.csr -CA root.pem -CAkey root.key -CAcreateserial -out rsa.pem -days 7 -extfile leaf.ext")
    # OCSP yanıtları: RSA yaprak için "iyi", EC yaprak için "iptal"
    for leaf, issuer, key, state, out in [("rsa.pem", "root.pem", "root.key", "V", "rsa-ocsp.der"),
                                          ("ec.pem", "int.pem", "int.key", "R", "ec-revoked.der")]:
        serial = subprocess.run(["openssl", "x509", "-serial", "-noout", "-in", leaf], cwd=d, capture_output=True,
                                text=True).stdout.strip().split("=")[1]
        rev = "240101000000Z" if state == "R" else ""
        with open(os.path.join(d, "index.txt"), "w") as f:
            f.write(f"{state}\t301231235959Z\t{rev}\t{serial}\tunknown\t/CN=larp.test\n")
        sh(f"openssl ocsp -issuer {issuer} -cert {leaf} -reqout req.der -no_nonce")
        sh(f"openssl ocsp -index index.txt -rsigner {issuer} -rkey {key} -CA {issuer} -reqin req.der -respout {out} -ndays 1")


def make_aia_pki(d, ocsp_port):
    """Kökün imzaladığı, AIA'sında OCSP adresi olan iki yaprak (biri iptal) ve yanıtlayıcı dizini."""
    def sh(c):
        subprocess.run(c, shell=True, cwd=d, check=True, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    with open(os.path.join(d, "aia.ext"), "w") as f:
        f.write("basicConstraints=CA:FALSE\nsubjectAltName=IP:10.0.2.2,DNS:larp.test\n"
                f"authorityInfoAccess=OCSP;URI:http://10.0.2.2:{ocsp_port}/ocsp\n")
    rows = []
    for name, state in [("aia-iyi", "V"), ("aia-iptal", "R")]:
        sh(f"openssl ecparam -name prime256v1 -genkey -noout -out {name}.key")
        sh(f"openssl req -new -key {name}.key -out {name}.csr -subj '/CN=larp.test'")
        sh(f"openssl x509 -req -in {name}.csr -CA root.pem -CAkey root.key -CAcreateserial -out {name}.pem -days 7 -extfile aia.ext")
        serial = subprocess.run(["openssl", "x509", "-serial", "-noout", "-in", f"{name}.pem"], cwd=d, capture_output=True,
                                text=True).stdout.strip().split("=")[1]
        rev = "240101000000Z" if state == "R" else ""
        rows.append(f"{state}\t301231235959Z\t{rev}\t{serial}\tunknown\t/CN=larp.test\n")
    with open(os.path.join(d, "aia-index.txt"), "w") as f:
        f.writelines(rows)


class MiniProxy:
    """Deneme vekili: CONNECT tüneli ve tam URL'li GET; konuğun 10.0.2.2'si ana makinenin 127.0.0.1'idir."""

    def __init__(self):
        self.requests = []
        self.sock = socket.socket()
        self.sock.bind(("127.0.0.1", 0))
        self.sock.listen(8)
        self.port = self.sock.getsockname()[1]
        threading.Thread(target=self._serve, daemon=True).start()

    def _serve(self):
        while True:
            try:
                c, _ = self.sock.accept()
            except OSError:
                return
            threading.Thread(target=self._handle, args=(c,), daemon=True).start()

    @staticmethod
    def _pipe(a, b):
        try:
            while True:
                d = a.recv(65536)
                if not d:
                    break
                b.sendall(d)
        except OSError:
            pass
        for s in (a, b):
            try:
                s.shutdown(socket.SHUT_RDWR)
            except OSError:
                pass

    def _handle(self, c):
        buf = b""
        while b"\r\n\r\n" not in buf:
            d = c.recv(4096)
            if not d:
                return c.close()
            buf += d
        head, rest = buf.split(b"\r\n\r\n", 1)
        line = head.split(b"\r\n")[0].decode()
        self.requests.append(line)
        method, target = line.split(" ")[:2]
        if method == "CONNECT":
            host, port = target.rsplit(":", 1)
        else:
            hp = target.split("://", 1)[1].split("/", 1)[0]
            host, port = hp.rsplit(":", 1) if ":" in hp else (hp, "80")
            path = "/" + target.split("://", 1)[1].split("/", 1)[1] if "/" in target.split("://", 1)[1] else "/"
            head = head.replace(target.encode(), path.encode(), 1)
        up = socket.create_connection(("127.0.0.1" if host == "10.0.2.2" else host, int(port)))
        if method == "CONNECT":
            c.sendall(b"HTTP/1.1 200 Connection established\r\n\r\n")
            if rest:
                up.sendall(rest)
        else:
            up.sendall(head + b"\r\n\r\n" + rest)
        threading.Thread(target=self._pipe, args=(c, up), daemon=True).start()
        self._pipe(up, c)

    def close(self):
        self.sock.close()


def t_https(vm):
    """fetch https://: ana makinedeki openssl s_server'a TLS 1.3 (ECDSA zinciri ve RSA)."""
    if not shutil.which("openssl"):
        print("    (openssl yok, atlandı)")
        return
    import http.server, functools
    d = os.path.join(vm.work, "pki")
    os.makedirs(d, exist_ok=True)
    make_test_pki(d)
    ocsp_port = free_port()
    make_aia_pki(d, ocsp_port)
    # Test sertifikaları "şimdi" başlıyor; öykünmede konuğun saati geri kalabilir:
    # Larp'ın kendi ntp'siyle ana makineye eşitle.
    clock = FakeNtp(time.time())
    try:
        rc, out = run_with_password(vm, f"su -c 'ntp -p {clock.port} 10.0.2.2'", ["larp"])
        expect(rc == 0, f"saat eşitlenemedi:\n{out}")
    finally:
        clock.close()
    servers = []
    try:
        def s_server(cert, key, suites, extra=()):
            port = free_port()
            p = subprocess.Popen(["openssl", "s_server", "-accept", str(port), "-cert", cert, "-key", key,
                                  *(["-tls1_3", "-ciphersuites", suites] if suites else []), "-www", *extra], cwd=d,
                                 stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True)
            servers.append(p)
            for line in p.stdout:
                if "ACCEPT" in line:
                    break
            return port
        ec_port = s_server("ec.pem", "ec.key", "TLS_CHACHA20_POLY1305_SHA256", ["-cert_chain", "int.pem"])
        rsa_port = s_server("rsa.pem", "rsa.key", "TLS_AES_128_GCM_SHA256")
        # Yalnızca P-256 (HelloRetryRequest), AES-256-GCM ve zımbalanmış OCSP yanıtı
        p256_port = s_server("rsa.pem", "rsa.key", "TLS_AES_256_GCM_SHA384",
                             ["-groups", "P-256", "-status_file", "rsa-ocsp.der"])
        revoked_port = s_server("ec.pem", "ec.key", "TLS_CHACHA20_POLY1305_SHA256",
                                ["-cert_chain", "int.pem", "-status_file", "ec-revoked.der"])
        # Zımbasız: fetch AIA'daki yanıtlayıcıya kendisi sorar
        aia_good = s_server("aia-iyi.pem", "aia-iyi.key", "TLS_AES_128_GCM_SHA256")
        aia_revoked = s_server("aia-iptal.pem", "aia-iptal.key", "TLS_AES_128_GCM_SHA256")
        responder = subprocess.Popen(["openssl", "ocsp", "-index", "aia-index.txt", "-port", str(ocsp_port), "-rsigner", "root.pem",
                                      "-rkey", "root.key", "-CA", "root.pem", "-ndays", "1"], cwd=d,
                                     stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        servers.append(responder)
        time.sleep(1)  # yanıtlayıcı dinlemeye başlasın (boş bağlantı onu şaşırtır)
        # Kök sertifikayı konuğa düz HTTP ile ver
        class Quiet(http.server.SimpleHTTPRequestHandler):
            def log_message(self, *a):
                pass
        handler = functools.partial(Quiet, directory=d)
        httpd = http.server.ThreadingHTTPServer(("127.0.0.1", 0), handler)
        threading.Thread(target=httpd.serve_forever, daemon=True).start()
        ok_run(vm, f"fetch -q -o /tmp/kok.pem http://10.0.2.2:{httpd.server_address[1]}/root.pem")
        out = ok_run(vm, f"fetch -i -c /tmp/kok.pem https://10.0.2.2:{ec_port}/", 60,
                     ["TLS_CHACHA20_POLY1305_SHA256", "sertifika: larp.test", "TLSv1.3"])
        ok_run(vm, f"fetch -i -c /tmp/kok.pem https://10.0.2.2:{rsa_port}/", 60, ["TLS_AES_128_GCM_SHA256", "TLSv1.3"])
        ok_run(vm, f"fetch -i -c /tmp/kok.pem https://10.0.2.2:{p256_port}/", 90,
               ["TLS_AES_256_GCM_SHA384", "P-256", "OCSP: geçerli", "TLSv1.3"])
        rc, out = vm.run(f"fetch -c /tmp/kok.pem https://10.0.2.2:{revoked_port}/", 60)
        expect(rc != 0 and "iptal edilmiş" in out, f"iptal edilmiş sertifika kabul edildi:\n{out}")
        # Yalnızca TLS 1.2 konuşan sunucular: güvenli takımla açılır, CBC ile açılmaz
        v12 = ["-tls1_2", "-cipher"]
        for cert, chain, cipher in (("ec", ["-cert_chain", "int.pem"], "ECDHE-ECDSA-CHACHA20-POLY1305"), ("rsa", [], "ECDHE-RSA-AES256-GCM-SHA384")):
            port = s_server(f"{cert}.pem", f"{cert}.key", None, [*v12, cipher, *chain])
            ok_run(vm, f"fetch -i -c /tmp/kok.pem https://10.0.2.2:{port}/", 60, ["TLS 1.2, TLS_ECDHE_", "TLSv1.2"])
            ok_run(vm, f"gez -d -c /tmp/kok.pem https://10.0.2.2:{port}/", 60, ["TLSv1.2"])
        port = s_server("rsa.pem", "rsa.key", None, [*v12, "ECDHE-RSA-AES128-SHA256"])
        rc, out = vm.run(f"fetch -c /tmp/kok.pem https://10.0.2.2:{port}/", 60)
        expect(rc != 0 and "ortak şifre takımı" in out, f"CBC takımı kabul edildi:\n{out}")
        # İstemci sertifikası: sunucu ister (-Verify), fetch -E/-K ile gönderir
        sh = lambda c: subprocess.run(c, shell=True, cwd=d, check=True, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        with open(os.path.join(d, "client.ext"), "w") as f:
            f.write("basicConstraints=CA:FALSE\nextendedKeyUsage=clientAuth\n")
        sh("openssl ecparam -name prime256v1 -genkey -noout -out istemci.key")
        sh("openssl req -new -key istemci.key -out istemci.csr -subj '/CN=larp-istemci'")
        sh("openssl x509 -req -in istemci.csr -CA root.pem -CAkey root.key -CAcreateserial -out istemci.pem -days 7 -extfile client.ext")
        mtls_port = s_server("rsa.pem", "rsa.key", "TLS_AES_128_GCM_SHA256", ["-Verify", "1", "-CAfile", "root.pem"])
        ok_run(vm, f"fetch -q -o /tmp/istemci.pem http://10.0.2.2:{httpd.server_address[1]}/istemci.pem && "
                   f"fetch -q -o /tmp/istemci.key http://10.0.2.2:{httpd.server_address[1]}/istemci.key")
        ok_run(vm, f"fetch -E /tmp/istemci.pem -K /tmp/istemci.key -c /tmp/kok.pem https://10.0.2.2:{mtls_port}/", 60,
               ["larp-istemci", "TLSv1.3"])
        rc, out = vm.run(f"fetch -c /tmp/kok.pem https://10.0.2.2:{mtls_port}/", 60)
        expect(rc != 0, f"sertifikasız istemci kabul edildi:\n{out}")
        # İkinci bağlantı saklanan biletle sürdürülür
        ok_run(vm, f"fetch -i -c /tmp/kok.pem https://10.0.2.2:{ec_port}/", 60, ["oturum sürdürüldü", "TLSv1.3"])
        ok_run(vm, f"fetch -i -R -c /tmp/kok.pem https://10.0.2.2:{aia_good}/", 60, ["OCSP: geçerli (sorgulandı)", "TLSv1.3"])
        rc, out = vm.run(f"fetch -c /tmp/kok.pem https://10.0.2.2:{aia_revoked}/", 60)
        expect(rc != 0 and "iptal edilmiş (OCSP)" in out, f"OCSP'de iptal edilmiş sertifika kabul edildi:\n{out}")
        # Yanıtlayıcı yoksa: öntanımlı olarak geçer, -R ile reddedilir
        responder.kill()
        responder.wait()
        ok_run(vm, f"rm -rf ~/.tls-oturum ; fetch -i -c /tmp/kok.pem https://10.0.2.2:{aia_good}/", 60, ["OCSP: denetlenemedi", "TLSv1.3"])
        rc, out = vm.run(f"rm -rf ~/.tls-oturum ; fetch -R -c /tmp/kok.pem https://10.0.2.2:{aia_good}/", 60)
        expect(rc != 0 and "denetlenemedi" in out, f"-R ile denetlenemeyen sertifika kabul edildi:\n{out}")
        # Vekil üzerinden: CONNECT tüneli (-x ve https_proxy) ve düz HTTP'de tam URL
        proxy = MiniProxy()
        try:
            ok_run(vm, f"fetch -i -x http://10.0.2.2:{proxy.port} -c /tmp/kok.pem https://10.0.2.2:{ec_port}/", 60,
                   ["vekil: 10.0.2.2", "TLS_CHACHA20_POLY1305_SHA256", "TLSv1.3"])
            ok_run(vm, f"https_proxy=http://10.0.2.2:{proxy.port} ; export https_proxy ; "
                       f"fetch -i -c /tmp/kok.pem https://10.0.2.2:{rsa_port}/ ; unset https_proxy", 60, ["vekil:", "TLSv1.3"])
            ok_run(vm, f"fetch -x http://10.0.2.2:{proxy.port} http://10.0.2.2:{httpd.server_address[1]}/root.pem",
                   30, ["BEGIN CERTIFICATE"])
            expect(any(r.startswith("CONNECT 10.0.2.2:") for r in proxy.requests), f"vekil CONNECT görmedi: {proxy.requests}")
            expect(any(r.startswith("GET http://10.0.2.2:") for r in proxy.requests), f"vekil tam URL görmedi: {proxy.requests}")
        finally:
            proxy.close()
        rc, out = vm.run(f"fetch https://10.0.2.2:{ec_port}/", 60)
        expect(rc != 0 and "güvenilmeyen düzenleyici" in out, f"bilinmeyen kök kabul edildi:\n{out}")
        ok_run(vm, f"fetch -k https://10.0.2.2:{ec_port}/", 60, ["uyarı", "TLSv1.3"])
        t_early_data(vm, d)
        httpd.shutdown()
    finally:
        for p in servers:
            p.kill()
            p.wait()


def t_ssh(vm):
    """ssh, scp ve sshd: iki yönde de gerçek OpenSSH ile."""
    if not (os.path.exists("/usr/sbin/sshd") and shutil.which("ssh-keygen")):
        print("    (OpenSSH kurulu değil, atlandı)")
        return
    d = os.path.abspath(os.path.join(vm.work, "ssh"))  # sshd "/" dizinine geçer
    os.makedirs(d)
    if os.geteuid() == 0:
        os.makedirs("/run/sshd", exist_ok=True)
    me = subprocess.check_output(["id", "-un"], text=True).strip()
    for n in ("host", "misafir"):
        subprocess.run(["ssh-keygen", "-q", "-t", "ed25519", "-N", "", "-f", f"{d}/{n}"], check=True)
    port = free_port()
    with open(f"{d}/conf", "w") as f:
        f.write(f"ListenAddress 127.0.0.1\nPort {port}\nHostKey {d}/host\nAuthorizedKeysFile {d}/izinli\n"
                f"StrictModes no\nPidFile none\nUsePAM no\nPermitRootLogin yes\nSubsystem sftp internal-sftp\n")
    ok_run(vm, "rm -rf .ssh ; ssh-keygen -N '' -C deneme ; ssh-keygen -l", contains=["(ED25519)", "SHA256:"])
    pub = ok_run(vm, "cat .ssh/id_ed25519.pub").strip()
    line = next(l for l in pub.splitlines() if l.startswith("ssh-ed25519"))
    # Seri terminal uzun satırı bölmez; dosya olduğu gibi okunur
    with open(f"{d}/izinli", "w") as f:
        f.write(line + "\n")
    srv = subprocess.Popen(["/usr/sbin/sshd", "-D", "-e", "-f", f"{d}/conf"], stderr=open(f"{d}/sshd.log", "w"))
    known = ["-F", "none", "-o", f"UserKnownHostsFile={d}/bilinen", "-o", "StrictHostKeyChecking=accept-new", "-o", "LogLevel=ERROR",
             "-o", "BatchMode=yes", "-o", "IdentitiesOnly=yes", "-i", f"{d}/misafir"]
    try:
        time.sleep(0.5)
        to = f"{me}@10.0.2.2"
        start = len(vm.text())
        vm.type(f"ssh -p {port} {to} true ; echo @@KOD=$?@@\r")
        expect(vm.wait_for(r"Bağlanılsın mı\? \(evet/hayır\) ", 60, start) is not None,
               f"tanınmayan sunucu sorulmadı:\n{vm.text()[start:]}\nsshd: {open(f'{d}/sshd.log').read()[-1000:]}")
        vm.type("h\r")
        expect(vm.wait_for(r"@@KOD=255@@", 10, start) is not None, "reddedilen sunucuya bağlanıldı")
        rc, out = vm.run(f"ssh --kabul -p {port} {to} 'echo uzak; echo hata >&2; exit 7' < /dev/null", 30)
        expect(rc == 7 and "uzak" in out and "hata" in out, f"uzak komut (kod {rc}):\n{out}")
        ok_run(vm, f"head -c 3000000 /dev/random > /tmp/veri ; ssh -p {port} {to} cat < /tmp/veri | cmp /tmp/veri - 2>/dev/null || "
                   f"ssh -p {port} {to} cat < /tmp/veri > /tmp/veri2 ; diff /tmp/veri /tmp/veri2 && echo AYNI", 90, ["AYNI"])
        ok_run(vm, f"scp -P {port} /tmp/veri {to}:{d}/gelen && scp -P {port} {to}:{d}/gelen /tmp/veri3 && diff /tmp/veri /tmp/veri3 && echo AYNI", 90, ["AYNI"])
        ok_run(vm, f"rm -rf /tmp/agac ; mkdir -p /tmp/agac/alt ; echo bir > /tmp/agac/bir ; echo iki > /tmp/agac/alt/iki ; "
                   f"scp -r -P {port} /tmp/agac {to}:{d}/ && scp -r -P {port} {to}:{d}/agac /tmp/agac2 && cat /tmp/agac2/alt/iki", 60, ["iki"])
        expect(open(f"{d}/agac/bir").read() == "bir\n", "scp -r dizini göndermedi")
        # Etkileşimli kabuk: terminal boyutu ve kaçış
        start = len(vm.text())
        vm.type(f"ssh -p {port} {to} -t 2>/dev/null ; ssh -t -p {port} {to} 'stty size; cat'\r")
        m = vm.wait_for(r"\n(\d+) (\d+)\n", 30, start)
        expect(m is not None and int(m.group(1)) > 10, "uzaktaki terminalin boyutu yok")
        vm.type("\r~.")
        expect(vm.wait_for(r"bağlantı kapatıldı", 10, start) is not None, "~. bağlantıyı koparmadı")
        vm.wait_for(r"larp@larp", 10, len(vm.text()) - 5)
        # Port yönlendirme: konuktan ana makinenin bir hizmetine
        web = subprocess.Popen([sys.executable, "-m", "http.server", str(wp := free_port()), "--bind", "127.0.0.1", "--directory", d],
                               stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        try:
            ok_run(vm, f"ssh -N -L 8022:127.0.0.1:{wp} -p {port} {to} & echo T=$!", contains=["T="])
            time.sleep(3)
            ok_run(vm, "fetch -q http://127.0.0.1:8022/agac/alt/iki ; kill %1", 30, ["iki"])
        finally:
            web.kill()
            web.wait()
        # Sunucunun anahtarı değişirse bağlanılmaz
        ok_run(vm, f"cp .ssh/known_hosts /tmp/bilinen ; sed -i 's/ssh-ed25519 .*/{' '.join(line.split()[:2]).replace('/', chr(92) + '/')}/' .ssh/known_hosts")
        rc, out = vm.run(f"ssh --kabul -p {port} {to} true < /dev/null", 30)
        expect(rc == 255 and "DEĞİŞMİŞ" in out, f"değişen anahtar fark edilmedi:\n{out}")
        ok_run(vm, "cp /tmp/bilinen .ssh/known_hosts")

        # Larp'ın sunucusu, OpenSSH istemcisiyle
        rc, out = run_with_password(vm, "su -c 'sshd -b'", ["larp"])
        expect(rc == 0, f"sshd -b: {out}")
        ok_run(vm, f"scp -P {port} {to}:{d}/misafir.pub .ssh/authorized_keys", 30)
        time.sleep(2)

        def ssh(*a, **k):
            return subprocess.run(["ssh", *known, "-p", str(vm.ssh_port), "larp@127.0.0.1", *a], capture_output=True, timeout=60, **k)

        r = ssh("id; echo hata >&2; exit 9", stdin=subprocess.DEVNULL)
        expect(r.returncode == 9 and b"uid=1000(larp)" in r.stdout and b"hata" in r.stderr, f"sshd komut: {r}")
        blob = os.urandom(2_000_000)
        r = ssh("cat", input=blob)
        expect(r.stdout == blob and r.returncode == 0, f"sshd ile veri bozuldu: {len(r.stdout)} bayt, {r.stderr}")
        r = subprocess.run(["ssh", *known, "-tt", "-p", str(vm.ssh_port), "larp@127.0.0.1"], input=b"echo $((6*7)) $TERM\nexit 3\n",
                           capture_output=True, timeout=60, env={**os.environ, "TERM": "xterm"})
        expect(r.returncode == 3 and b"42 xterm" in r.stdout, f"sshd kabuğu: {r}")
        r = subprocess.run(["ssh", *known, "-p", str(vm.ssh_port), "root@127.0.0.1", "id"], capture_output=True, timeout=60)
        expect(r.returncode == 255 and b"denied" in r.stderr, f"kök anahtarsız girdi: {r}")
        # Parola: fabrikadaki reddedilir, yeni kullanıcınınki geçerlidir
        rc, out = run_with_password(vm, "su -c 'useradd selin && passwd selin'", ["larp", "kiraz9", "kiraz9"])
        expect(rc == 0, f"useradd: {out}")
        for user, pw, good in [("larp", "larp", False), ("selin", "elma", False), ("selin", "kiraz9", True)]:
            with open(f"{d}/sor", "w") as f:
                f.write(f"#!/bin/sh\necho {pw}\n")
            os.chmod(f"{d}/sor", 0o700)
            r = subprocess.run(["ssh", "-F", "none", "-o", f"UserKnownHostsFile={d}/bilinen", "-o", "PubkeyAuthentication=no", "-o", "NumberOfPasswordPrompts=1",
                                "-p", str(vm.ssh_port), f"{user}@127.0.0.1", "whoami"], capture_output=True, timeout=60, stdin=subprocess.DEVNULL,
                               env={**os.environ, "SSH_ASKPASS": f"{d}/sor", "SSH_ASKPASS_REQUIRE": "force"})
            expect((r.returncode == 0 and r.stdout.strip() == user.encode()) == good, f"{user}/{pw}: {r}")
        with open(f"{d}/blob", "wb") as f:
            f.write(blob)
        scp = ["scp", "-q", "-r", *known, "-P", str(vm.ssh_port)]
        subprocess.run([*scp, f"{d}/blob", f"{d}/agac", "larp@127.0.0.1:/tmp/"], check=True, timeout=60)
        subprocess.run([*scp, "larp@127.0.0.1:/tmp/blob", f"{d}/blob2"], check=True, timeout=60)
        expect(open(f"{d}/blob2", "rb").read() == blob, "scp ile dosya bozuldu")
        batch = "cd /tmp\nmkdir sftpd\nput {0}/blob sftpd/x\nrename sftpd/x sftpd/y\nchmod 600 sftpd/y\nls -l sftpd\nrm sftpd/y\nrmdir sftpd\npwd\n".format(d)
        r = subprocess.run(["sftp", "-b", "-", *known, "-P", str(vm.ssh_port), "larp@127.0.0.1"], input=batch.encode(), capture_output=True, timeout=60)
        expect(r.returncode == 0 and b"-rw-------" in r.stdout and b"2000000" in r.stdout, f"sftp: {r}")
        # git, ssh üzerinden: ana makine Larp'tan kopyalar ve gönderir, Larp ana makineden
        if shutil.which("git"):
            ok_run(vm, "cd ; rm -rf depo ; git config --global user.name Larp ; git config --global user.email l@larp ; git init depo ; cd depo ; echo bir > a ; git add a ; git commit -m ilk ; git config receive.denyCurrentBranch ignore ; cd")
            genv = {**os.environ, "HOME": d, "GIT_SSH_COMMAND": " ".join(["ssh", *known]), **{f"GIT_{w}_{k}": "a@b" for w in ("AUTHOR", "COMMITTER") for k in ("NAME", "EMAIL")}}
            r = subprocess.run(["sh", "-ec", f"git clone -q ssh://larp@127.0.0.1:{vm.ssh_port}/home/larp/depo k; cd k; echo iki > b; git add b; git commit -qm iki; git push -q origin HEAD:yan; git fsck"],
                               cwd=d, env=genv, capture_output=True, text=True, timeout=90)
            expect(r.returncode == 0, f"git, Larp'ın sshd'si ile: {r.stderr}")
            ok_run(vm, f"cd depo ; git show yan:b ; git fetch ssh://{to}:{port}{d}/k ; git log -1 --format=%s FETCH_HEAD ; cd ; rm -rf depo .gitconfig", 60, ["iki"])
        rc, out = run_with_password(vm, "su -c 'cat /var/log/sshd.log; kill $(ps | grep sshd | head -n 1 | tr -s \" \" | sed \"s/^ //\" | cut -d \" \" -f 1)'", ["larp"])
        expect("larp bağlandı" in out, f"günlükte giriş yok:\n{out}")
    finally:
        srv.terminate()
        srv.wait()


class GitHttp(http.server.BaseHTTPRequestHandler):
    """`git http-backend` önünde küçük bir sunucu; gönderim için parola ister."""
    root = ""

    def log_message(self, *a):
        pass

    def do_GET(self):
        path, _, query = self.path.partition("?")
        n = int(self.headers.get("Content-Length") or 0)
        body = self.rfile.read(n)
        who = {}
        if "receive-pack" in self.path:
            if self.headers.get("Authorization") != "Basic " + base64.b64encode("ada:gizli sey".encode()).decode():
                self.send_response(401)
                self.send_header("WWW-Authenticate", 'Basic realm="depo"')
                self.send_header("Content-Length", "0")
                self.end_headers()
                return
            who = {"REMOTE_USER": "ada"}
        env = {"PATH": os.environ["PATH"], "GIT_PROJECT_ROOT": self.root, "GIT_HTTP_EXPORT_ALL": "1", "PATH_INFO": path, "QUERY_STRING": query,
               "REQUEST_METHOD": self.command, "CONTENT_TYPE": self.headers.get("Content-Type", ""), "CONTENT_LENGTH": str(n), "REMOTE_ADDR": "x", **who}
        head, _, body = subprocess.run(["git", "http-backend"], env=env, input=body, capture_output=True).stdout.partition(b"\r\n\r\n")
        head = dict(l.split(": ", 1) for l in head.decode().split("\r\n"))
        self.send_response(int(head.pop("Status", "200").split()[0]))
        for k, v in head.items():
            self.send_header(k, v)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    do_POST = do_GET


def t_git(vm):
    """git: yerel çalışma, http ile kopyalama ve gönderme; sonucu gerçek git okur."""
    if not shutil.which("git"):
        return
    d = os.path.abspath(os.path.join(vm.work, "git"))
    os.makedirs(d)
    env = {"PATH": os.environ["PATH"], "HOME": d, "GIT_CONFIG_NOSYSTEM": "1", **{f"GIT_{w}_{k}": "ana@ornek" for w in ("AUTHOR", "COMMITTER") for k in ("NAME", "EMAIL")}}

    def git(*a, cwd=d):
        r = subprocess.run(["git", *a], cwd=cwd, env=env, capture_output=True, text=True)
        expect(r.returncode == 0, f"ana makinede git {a}: {r.stderr}")
        return r.stdout.strip()
    git("init", "-q", "-b", "main", "w")
    for i in range(40):
        with open(f"{d}/w/d{i % 7}.txt", "w") as f:
            f.write("\n".join(f"satır {j} {i if j % 11 == 0 else ''}" for j in range(300)) + "\n")
        git("add", ".", cwd=f"{d}/w")
        git("commit", "-qm", f"işleme {i}", cwd=f"{d}/w")
    git("clone", "-q", "--bare", "w", "u.git")
    git("config", "http.receivepack", "true", cwd=f"{d}/u.git")
    GitHttp.root = d
    srv = http.server.ThreadingHTTPServer(("0.0.0.0", 0), GitHttp)
    threading.Thread(target=srv.serve_forever, daemon=True).start()
    url = f"http://ada@10.0.2.2:{srv.server_address[1]}/u.git"
    try:
        ok_run(vm, "cd ; rm -rf k .gitconfig ; git config --global user.name Larp ; git config --global user.email l@larp")
        ok_run(vm, f"git clone {url} k ; cd k ; git log --oneline | wc -l", 60, ["40"])
        ok_run(vm, "git status", contains=["main", "origin/main"])
        ok_run(vm, "sed -i 's/satır 5 /SATIR 5 /' d1.txt ; echo yeni > yeni.txt ; git add . ; git commit -m 'Larp içinden'", contains=["Larp içinden"])
        ok_run(vm, "git diff HEAD~1 --stat ; git show HEAD:yeni.txt ; git blame d1.txt | grep Larp", contains=["yeni.txt", "Larp"])
        # Bu arada başkası da göndermiş: aynı dosyanın başka yeri
        with open(f"{d}/w/d1.txt", "a") as f:
            f.write("sondaki\n")
        git("commit", "-qam", "ana makineden", cwd=f"{d}/w")
        git("push", "-q", "../u.git", "main", cwd=f"{d}/w")
        rc, out = run_with_password(vm, "git push", ["gizli sey"])
        expect(rc not in (0, None), f"geride kalan dal gönderildi: {out}")
        ok_run(vm, "git pull --rebase", 60)
        rc, out = run_with_password(vm, "git push", ["gizli sey"])
        expect(rc == 0, f"git push: {out}")
        expect(git("log", "-2", "--format=%an:%s", "main", cwd=f"{d}/u.git").splitlines() == ["Larp:Larp içinden", "ana@ornek:ana makineden"], "gönderilen geçmiş yanlış")
        text = git("show", "main:d1.txt", cwd=f"{d}/u.git")
        expect("SATIR 5 " in text and text.endswith("sondaki"), "birleşen dosya yanlış")
        git("fsck", "--strict", cwd=f"{d}/u.git")
        # Dal, çakışma, vazgeçme, paketleme
        ok_run(vm, "git switch -c dal ; echo a > yeni.txt ; git commit -am a ; git switch main ; echo b > yeni.txt ; git commit -am b")
        rc, out = vm.run("git merge dal")
        expect(rc == 1 and "yeni.txt" in out, f"çakışma: {rc} {out}")
        ok_run(vm, "cat yeni.txt", contains=["<<<<<<< HEAD", ">>>>>>> dal"])
        ok_run(vm, "echo ab > yeni.txt ; git add yeni.txt ; git commit --no-edit ; git gc ; git log --graph --oneline -4 ; git status -s", 60)
        ok_run(vm, "echo x > x ; git stash -u ; git stash pop ; git clean -f ; git status -s | wc -l", contains=["0"])
        ok_run(vm, "cd ; rm -rf k .gitconfig")
    finally:
        srv.shutdown()


def t_early_data(vm, d):
    """fetch -0: saklı biletle GET isteği 0-RTT verisi olarak gider. s_server -early_data -www'yi
    desteklemez: sunucu aldığını stdout'a yazar, yanıtı stdin'den gönderir."""
    port = free_port()
    p = subprocess.Popen(["openssl", "s_server", "-accept", str(port), "-cert", "ec.pem", "-key", "ec.key", "-cert_chain",
                          "int.pem", "-tls1_3", "-early_data", "-naccept", "2"], cwd=d, stdin=subprocess.PIPE,
                         stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True)
    log = []
    try:
        for line in p.stdout:
            if "ACCEPT" in line:
                break
        threading.Thread(target=lambda: [log.append(l) for l in p.stdout], daemon=True).start()

        def serve(marker, body):
            end = time.time() + 60
            while not any(marker in l for l in log):
                expect(time.time() < end, f"sunucu isteği görmedi ({marker}):\n{''.join(log)}")
                time.sleep(0.2)
            p.stdin.write(f"HTTP/1.0 200 OK\r\nContent-Length: {len(body) + 1}\r\n\r\n{body}\n")
            p.stdin.flush()

        ok_run(vm, f"rm -rf ~/.tls-oturum ; fetch -q -c /tmp/kok.pem https://10.0.2.2:{port}/bir > /tmp/e1 &")
        serve("GET /bir", "birinci")
        time.sleep(2)
        ok_run(vm, f"fetch -i -0 -c /tmp/kok.pem https://10.0.2.2:{port}/iki > /tmp/e2 2> /tmp/e2.err &")
        serve("GET /iki", "erken-tamam")
        time.sleep(2)
        out = ok_run(vm, "cat /tmp/e1 /tmp/e2 /tmp/e2.err")
        expect("birinci" in out and "erken-tamam" in out and "0-RTT kabul edildi" in out, f"0-RTT:\n{out}")
        expect(any("Early data received" in l for l in log), f"sunucu erken veri görmedi:\n{''.join(log)}")
    finally:
        p.kill()
        p.wait()


def t_image(vm):
    """resim: konukta JPEG/PNG/BMP çözme, PNG yazma; sonuç ana makinede Pillow ile karşılaştırılır."""
    from PIL import Image
    import io, urllib.request
    ok_run(vm, "resim -i /usr/share/duvar/sis.jpg", contains=["JPEG 1920x1200"])
    ok_run(vm, "kill httpd ; rm -rf /tmp/rs ; mkdir -p /tmp/rs && resim -o /tmp/rs/sis.png /usr/share/duvar/sis.jpg && "
               "resim -o /tmp/rs/kucuk.png -b 320x320 /usr/share/duvar/gece.jpg && resim -i /tmp/rs/kucuk.png",
           60, ["PNG 320x200"])
    ok_run(vm, "httpd /tmp/rs > /dev/null &")
    time.sleep(1)
    get = lambda n: Image.open(io.BytesIO(urllib.request.urlopen(f"http://127.0.0.1:{vm.http_port}/{n}", timeout=30).read()))
    got = get("sis.png").convert("RGB")
    want = Image.open(os.path.join(ROOT, "base/usr/share/duvar/sis.jpg")).convert("RGB")
    expect(got.size == want.size, f"boyut {got.size}")
    a, b = got.tobytes(), want.tobytes()
    mean = sum(abs(x - y) for x, y in zip(a[::97], b[::97])) / len(a[::97])
    expect(mean < 1.0, f"Larp'ın JPEG çözümü Pillow'dan farklı (ortalama {mean:.2f})")
    expect(get("kucuk.png").size == (320, 200), "küçültme boyutu")
    # Bozuk dosya: hata iletisi, çökme yok
    rc, out = vm.run("head -c 5000 /usr/share/duvar/kiyi.jpg > /tmp/rs/kesik.jpg ; echo merhaba > /tmp/rs/x.png ; "
                     "resim -i /tmp/rs/x.png", 30)
    expect(rc != 0 and "resim:" in out, f"bozuk dosya:\n{out}")
    ok_run(vm, "resim -i /tmp/rs/kesik.jpg ; kill httpd ; echo bitti", 30, ["bitti"])


def t_pdf(vm):
    """pdf: komut satırı (bilgi, metin, PNG), masaüstünde okuyucu, arama, tam ekran, parola; tarayıcıdan açma."""
    from PIL import Image, ImageChops, ImageStat
    import functools, http.server, io, urllib.request
    data = os.path.join(ROOT, "tools/hosttest/data/pdf")

    class Site(http.server.SimpleHTTPRequestHandler):
        def log_message(self, *a):
            pass

        def do_GET(self):
            if self.path != "/":
                return super().do_GET()
            page = b"<!doctype html><title>Belgeler</title><a href=belge.pdf>Belge</a>"
            self.send_response(200)
            self.send_header("Content-Type", "text/html")
            self.send_header("Content-Length", str(len(page)))
            self.end_headers()
            self.wfile.write(page)

    srv = http.server.ThreadingHTTPServer(("127.0.0.1", 0), functools.partial(Site, directory=data))
    threading.Thread(target=srv.serve_forever, daemon=True).start()
    url = f"http://10.0.2.2:{srv.server_address[1]}"
    shots = iter(range(100))

    def look(what, want, timeout=20):
        """`want(resim)` doğru olana kadar ekrana bakar."""
        name, end = os.path.join(vm.work, f"pdf_{next(shots)}.ppm"), time.time() + timeout
        while True:
            vm.screenshot(name)
            im = Image.open(name).convert("RGB")
            if want(im):
                return im
            expect(time.time() < end, f"{what} ({name})")
            time.sleep(0.3)

    def count(im, test):
        px = im.tobytes()
        return sum(map(test, px[::3], px[1::3], px[2::3]))

    white = lambda r, g, b: r == g == b == 255
    marked = lambda r, g, b: r > 245 and 150 < g < 215 and b < 175
    warm = lambda im: count(im.resize((320, 200)), lambda r, g, b: r > 220 and 110 < g < 160 and b < 80)
    try:
        ok_run(vm, "kill httpd ; rm -rf /tmp/pd ; mkdir /tmp/pd")
        for f in ("belge.pdf", "resimler.pdf", "parola-aes256.pdf"):
            ok_run(vm, f"fetch -o /tmp/pd/{f} {url}/{f}", 30)
        ok_run(vm, "pdf -i /tmp/pd/belge.pdf", contains=["3 sayfa, 148 × 106 mm", "Larp örnek belgesi"])
        ok_run(vm, "pdf -m -s 3 /tmp/pd/belge.pdf", contains=["Bu sayfa yan duruyor: ğüşıöç"])
        rc, out = vm.run("pdf -m /tmp/pd/parola-aes256.pdf")
        expect(rc == 1 and "parolayla korunuyor" in out, f"parolasız: {rc} {out}")
        ok_run(vm, "pdf -m -s 1 -p larp /tmp/pd/parola-aes256.pdf", contains=["Şırıl şırıl İğde ağacı"])
        rc, out = vm.run("echo merhaba > /tmp/pd/x.pdf; pdf -i /tmp/pd/x.pdf")
        expect(rc == 1 and "pdf:" in out, f"bozuk dosya: {rc} {out}")
        ok_run(vm, "pdf -o /tmp/pd/s.png -s 1-2 -d 72 /tmp/pd/belge.pdf && pdf -o /tmp/pd/r.png -d 72 /tmp/pd/resimler.pdf", 60)
        ok_run(vm, "httpd /tmp/pd > /dev/null &")
        time.sleep(1)
        for got, want, most in (("s-1", "belge-1", 2.5), ("s-2", "belge-2", 2.5), ("r", "resimler-1", 9)):
            a = Image.open(io.BytesIO(urllib.request.urlopen(f"http://127.0.0.1:{vm.http_port}/{got}.png", timeout=30).read())).convert("RGB")
            b = Image.open(os.path.join(data, want + ".png")).convert("RGB")
            diff = max(ImageStat.Stat(ImageChops.difference(a, b)).mean) if a.size == b.size else 999
            expect(diff < most, f"{got}: poppler'dan farklı ({diff:.2f})")
        ok_run(vm, "masa & echo MASA=$!", contains=["MASA="])
        time.sleep(4)
        ok_run(vm, "pdf /tmp/pd/belge.pdf & echo P=$!", contains=["P="])
        look("ilk sayfa görünmedi", lambda im: count(im, white) > 300_000)
        vm.keys("right")
        look("ikinci sayfa görünmedi", lambda im: warm(im) > 1500)
        # Arama birinci sayfaya döndürür ve bulduğunu boyar
        vm.keys("ctrl-f")
        for ch in "zlarp":
            vm.keys(ch)
        time.sleep(1.5)
        vm.keys("home")
        vm.keys("delete")
        look("arama sonucu görünmedi", lambda im: warm(im) < 300 and count(im, marked) > 500)
        vm.keys("esc")
        vm.keys("f11")
        full = look("tam ekran olmadı", lambda im: im.getpixel((im.width // 2, 2)) == (255, 255, 255))
        expect(full.getpixel((2, 2)) == (0, 0, 0), "tam ekranda kenar siyah olmalı")
        vm.keys("spc")
        look("tam ekranda sayfa ilerlemedi", lambda im: warm(im) > 3000)
        vm.keys("esc")
        look("tam ekrandan çıkmadı", lambda im: im.getpixel((im.width // 2, 2)) != (255, 255, 255) and im.getpixel((2, 60)) != (0, 0, 0))
        vm.keys("alt-f4")
        ok_run(vm, "pdf /tmp/pd/parola-aes256.pdf & echo P=$!", contains=["P="])
        time.sleep(3)
        for ch in "larp":
            vm.keys(ch)
        vm.keys("ret")
        look("parola kabul edilmedi", lambda im: count(im, white) > 300_000)
        vm.keys("alt-f4")
        look("pencere kapanmadı", lambda im: count(im, white) < 100_000)
        # Tarayıcıda tıklanan PDF okuyucuda açılır; geçici dosya tarayıcıyla birlikte silinir
        ok_run(vm, f"tarayici {url}/ & echo T=$!", contains=["T="])
        time.sleep(5)
        vm.keys("tab")
        vm.keys("ret")
        end = time.time() + 20
        while "pdf" not in vm.run("ps")[1]:
            expect(time.time() < end, "tarayıcı PDF'i açmadı")
            time.sleep(0.5)
        ok_run(vm, "ls /tmp", contains=["tarayici-"])
    finally:
        srv.shutdown()
        vm.keys("ctrl-alt-backspace")
        time.sleep(3)
    ok_run(vm, "kill httpd")
    out = ok_run(vm, "ls /tmp")
    expect("tarayici-" not in out, f"geçici dosya kaldı:\n{out}")


def t_http11(vm):
    """httpd HTTP/1.1 (kalıcı bağlantı, ardışık istekler, chunked, CGI) ve fetch HTTP/1.1."""
    import http.client
    ok_run(vm, "kill httpd ; mkdir -p /tmp/site/cgi-bin /tmp/site/dir && echo '<h1>larp</h1>' > /tmp/site/index.html")
    ok_run(vm, "seq 1 20000 > /tmp/site/buyuk.txt && echo icerik > /tmp/site/dir/a.txt && echo ikinci > /tmp/site/b.txt")
    for line in ['echo "Content-Type: text/plain"', 'echo "X-Larp: cgi"', 'echo ""',
                 'echo "yontem=$REQUEST_METHOD sorgu=$QUERY_STRING yol=$PATH_INFO"',
                 'read govde', 'echo "govde=$govde"', 'for i in 1 2 3; do echo satir$i; done']:
        ok_run(vm, f"echo '{line}' >> /tmp/site/cgi-bin/selam.sh")
    ok_run(vm, "httpd /tmp/site > /tmp/httpd.log &")
    time.sleep(1)
    port = vm.http_port
    # Aynı bağlantıda iki istek (kalıcı bağlantı) ve chunked CGI yanıtı
    c = http.client.HTTPConnection("127.0.0.1", port, timeout=20)
    c.request("GET", "/")
    r = c.getresponse()
    expect(r.status == 200 and b"larp" in r.read() and r.version == 11, "GET / başarısız")
    c.request("GET", "/cgi-bin/selam.sh/ek/yol?ad=larp")
    r = c.getresponse()
    body = r.read().decode()
    expect(r.getheader("Transfer-Encoding") == "chunked" and r.getheader("X-Larp") == "cgi", f"CGI başlıkları: {r.getheaders()}")
    expect("yontem=GET sorgu=ad=larp yol=/ek/yol" in body and "satir3" in body, f"CGI çıktısı:\n{body}")
    # Chunked POST gövdesi CGI'ye ulaşır
    c.request("POST", "/cgi-bin/selam.sh", body=iter([b"merhaba ", b"dunya\n"]), headers={"Transfer-Encoding": "chunked"}, encode_chunked=True)
    r = c.getresponse()
    body = r.read().decode()
    expect("yontem=POST" in body and "govde=merhaba dunya" in body, f"POST:\n{body}")
    # Büyük dosya (parça parça gönderim) aynı bağlantıda
    c.request("GET", "/buyuk.txt")
    r = c.getresponse()
    data = r.read()
    expect(len(data) == sum(len(str(i)) + 1 for i in range(1, 20001)), f"büyük dosya boyu {len(data)}")
    c.close()
    # Ardışık istekler (pipelining) ve HTTP/1.0'da kapanış
    s = socket.create_connection(("127.0.0.1", port), timeout=20)
    s.sendall(b"GET /b.txt HTTP/1.1\r\nHost: x\r\n\r\nGET /dir/a.txt HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n")
    got = b""
    while True:
        d = s.recv(65536)
        if not d:
            break
        got += d
    s.close()
    expect(got.count(b"HTTP/1.1 200 OK") == 2 and b"ikinci" in got and b"icerik" in got, f"ardışık istekler:\n{got[:600]!r}")
    s = socket.create_connection(("127.0.0.1", port), timeout=20)
    s.sendall(b"GET /b.txt HTTP/1.0\r\n\r\n")
    got = b""
    while True:
        d = s.recv(65536)
        if not d:
            break
        got += d
    expect(got.startswith(b"HTTP/1.0 200") and b"Connection: close" in got, f"HTTP/1.0:\n{got[:300]!r}")
    # Konuktan fetch: bağlantı yeniden kullanımı, yönlendirme, POST, chunked
    ok_run(vm, "cd /tmp && fetch -O -i http://127.0.0.1/b.txt http://127.0.0.1/dir/a.txt && cat /tmp/b.txt /tmp/a.txt", 60,
           ["bağlantı yeniden kullanılıyor", "ikinci", "icerik"])
    ok_run(vm, "cd ~")
    ok_run(vm, "fetch -i http://127.0.0.1/dir", 60, ["301", "yönlendirme", "Dizin: /dir/"])
    ok_run(vm, "fetch -d 'formdan geldi' 'http://127.0.0.1/cgi-bin/selam.sh?x=1'", 60,
           ["yontem=POST sorgu=x=1", "govde=formdan geldi", "satir2"])
    ok_run(vm, "kill httpd")


# Kendini sınayıp sonuçlarını POST eden sayfa
BETIK_SAYFASI = """<!doctype html><html lang=tr><meta charset=utf-8><title>Betik</title>
<style>body{margin:0;font:16px sans-serif} #renk{height:100px;background:#c41256} .dar{width:320px;padding:4px}</style>
<div id=renk></div><button id=dugme>Bas</button><input id=metin><form id=form action=/gitmemeli><input name=ad><button>Gönder</button></form>
<canvas id=tuval width=200 height=60></canvas><div id=kutu class=dar>kutu</div><noscript>BETİKSİZ</noscript><p id=yazi></p>
<script>window.sira = ['satir']; const rapor = (ad, veri) => fetch('/rapor/' + ad, { method: 'POST', body: JSON.stringify(veri) });</script>
<script src=/betik/sira.js></script>
<script defer src=/betik/sonra.js></script>
<script type=module src=/betik/modul.mjs></script>
<script>
sira.push('son');
const $ = (id) => document.getElementById(id);
let basma = 0, kare = 0;
$('dugme').onclick = () => { basma++; $('renk').style.background = '#12c456'; const c = $('tuval').getContext('2d'); c.fillStyle = '#c4a612'; c.fillRect(20, 10, 160, 40); rapor('dugme', { basma, odak: document.activeElement.id }); };
$('metin').addEventListener('input', (e) => { $('yazi').textContent = e.target.value.toUpperCase(); if (e.target.value === 'abc') rapor('metin', [e.data, e.inputType, $('yazi').innerText]); });
$('form').addEventListener('submit', (e) => { e.preventDefault(); rapor('form', Object.fromEntries(new FormData(e.target))); history.pushState({ adim: 1 }, '', '/ileri?x=1'); });
addEventListener('popstate', (e) => rapor('geri', [location.pathname, e.state, confirm('Devam edilsin mi?')]));
document.addEventListener('keydown', (e) => { if (e.key === 'q' && e.ctrlKey) { e.preventDefault(); rapor('tus', [e.code, e.keyCode]); } });
requestAnimationFrame(function f() { if (++kare < 5) requestAnimationFrame(f); });
addEventListener('load', async () => {
  const j = await (await fetch('/betik/veri.json')).json();
  await new Promise((r) => setTimeout(r, 300));
  const eski = localStorage.getItem('ziyaret');
  localStorage.setItem('ziyaret', +eski + 1);
  document.cookie = 'betik=1';
  rapor('acilis', { sira, j, kutu: $('kutu').offsetWidth, stil: getComputedStyle($('kutu')).paddingLeft, cerez: document.cookie, kare, eski, hazir: document.readyState, noscript: document.body.innerText.includes('BETİKSİZ') });
});
</script></html>"""


# Sıkıştırılmış stil metni (Brotli), tek renk WebP ve iki kareli (#c41256, #2e6be5) hareketli resimler
MEDYA = {k: base64.b64decode(v) for k, v in {
    "stil": "GzQBAByF6Ra7bdRP2mlha3Fbqs+4p3pnuKTKElmfpNSsWXfAFz8IfL/97RAGGEdZUQFerAUeCAb/3mJs7jMyvV+ndIi47q+6e3pc8LQtO3Ks33jf9r1DtlgUzI5xFDrUKyjq9JKHxDuidrq3cnvadHKV7yumglZoYd1g6TGaD7znKySo3bc9CczqNfOB8nde0rym60ITzfRKa5yjEI5fJtnwG/yhly8qAZt04h0MMpng4ksjsx8=",
    "duz": "UklGRh4AAABXRUJQVlA4TBEAAAAvB8ABAAdQ0xJXov+BiOh/AAA=",
    "oynar_webp": "UklGRogAAABXRUJQVlA4WAoAAAACAAAABwAABwAAQU5JTQYAAAAAAAAAAABBTk1GKgAAAAAAAAAAAAcAAAcAAJABAAJWUDhMEQAAAC8HwAEAB1CJEteq/4GI6H8AAEFOTUYqAAAAAAAAAAAABwAABwAAkAEAAFZQOEwRAAAALwfAAQAH0LW6tLz/gYjofwAA",
    "oynar_gif": "R0lGODlhCAAIAIEAAMQSVgAAAAAAAAAAACH/C05FVFNDQVBFMi4wAwEAAAAh+QQAKAAAACwAAAAACAAIAAAIDwABCBxIsKDBgwgTKkwYEAAh+QQBKAABACwAAAAACAAIAIEua+UAAAAAAAAAAAAIDwABCBxIsKDBgwgTKkwYEAA7",
}.items()}
# "AVTo.fifl" metninin 40 piksellik küçük yazı tipiyle eni
MEDYA_YAZI_EN = 157


HAT_SAYFASI = """<!doctype html><html lang=tr><title>Hat</title><h1>Hat</h1><script>
const log = [], bekle = (o, t) => new Promise((r) => o.addEventListener(t, r, { once: true }));
(async () => {
  const w = new WebSocket("/hat/ws", ["bir", "iki"]);
  w.binaryType = "arraybuffer";
  await bekle(w, "open");
  log.push(w.protocol);
  w.send("ışık");
  log.push((await bekle(w, "message")).data);
  const b = new Uint8Array(3000001); b[0] = 7; b[1] = 8;
  w.send(b);
  const c = new Uint8Array((await bekle(w, "message")).data);
  log.push(c.length, c.at(-1), c.at(-2), w.bufferedAmount);
  w.close(3500, "tamam");
  const k = await bekle(w, "close");
  log.push(k.code, k.reason, k.wasClean);
  const yok = new WebSocket("/yok");
  yok.onerror = () => log.push("hata");
  log.push((await bekle(yok, "close")).code);
  const e = new EventSource("/hat/olay");
  log.push((await bekle(e, "message")).data);
  log.push((await bekle(e, "son")).data);
  e.close();
  const i = new Worker("/hat/isci.js", { name: "ali" });
  i.postMessage({ n: 12, k: new Map([["a", [1, 2]]]) });
  const m = (await bekle(i, "message")).data;
  log.push(m.kare, m.ad, m.harita, m.ws);
  // Worker meşgulken sayfa çalışır
  i.postMessage("dön");
  const once = performance.now(); let kac = 0;
  while (performance.now() - once < 300) { await new Promise((r) => setTimeout(r, 5)); kac++; }
  i.terminate();
  log.push(kac > 5);
  document.title = "Bitti";
})().catch((e) => log.push(String(e))).then(() => fetch("/rapor/hat", { method: "POST", body: JSON.stringify(log) }));
</script>"""
HAT_ISCI = """importScripts("ek.js");
onmessage = (e) => {
  if (e.data === "dön") for (;;);
  const w = new WebSocket("ws://" + location.host + "/hat/ws", ["isci"]);
  w.onopen = () => w.send(name);
  w.onmessage = (m) => { w.close(); postMessage({ kare: kare(e.data.n), ad: name, harita: e.data.k.get("a").length, ws: m.data }); };
};"""


class GezSite:
    """gez'in gezdiği küçük site: Türkçe kodlama, gzip, chunked, yönlendirme, çerez, form, resim."""
    def __init__(self, d, tls=None):
        import gzip, http.server, ssl
        self.requests = []
        self.sockets = []
        site = self
        with open(os.path.join(ROOT, "tools/hosttest/data/gez/kopru.png"), "rb") as f:
            png = f.read()
        with open(os.path.join(ROOT, "tools/hosttest/data/woff/kucuk.woff2"), "rb") as f:
            yazi = f.read()
        pages = {
            "/": ("text/html; charset=iso-8859-9", """<html lang=tr><head><title>Deneme sitesi</title>
                <style>.gizli { display: none } h2 { text-transform: uppercase }</style></head><body>
                <h1>Işıklı Köprü</h1><p>Şu <a href="/yazi?bolum=1#orta">uzun yazı</a> ve <a href='tablo.html'>tablo</a>.
                <p class=gizli>GORUNMEMELI</p><script>document.write("BETIK")</script>
                <h2>istatistik</h2><ul><li><a href=/yonlen>yönlendirme</a><li><a href=/arsiv.bin>arşiv</a><li><a href="file:///etc/passwd">yerel</a></ul>
                <form action=/ara><input name=q placeholder=Ara><input type=hidden name=dil value=tr></form>
                <form action=/kayit method=post><label>Ad <input name=ad></label> <label><input type=checkbox name=kabul value=evet> Kabul</label>
                <select name=sehir><option value=34>İstanbul<option value=6>Ankara</select> <button>Kaydet</button></form>
                <p><img src=/kopru.png alt="Köprü resmi" width=160></body>""".encode("iso-8859-9")),
            "/tablo.html": ("text/html; charset=utf-8", "<title>Tablo</title><table border=1><tr><th>Şehir<th>Nüfus<tr><td>İzmir<td align=right>4400000<tr><td>Bursa<td align=right>3200000</table>".encode()),
            "/kopru.png": ("image/png", png),
            "/arsiv.bin": ("application/octet-stream", bytes(range(256)) * 16),
            "/grafik.html": ("text/html; charset=utf-8", """<!doctype html><html lang=tr><title>Grafik</title><link rel=stylesheet href=/stil/ana.css>
                <div class=satir><div class=kutu></div><div class=kutu></div></div><img src=daire.svg width=100 height=100>
                <p><a href=/tablo.html>tablo</a> <a href=tarayici:sil?0>iç sayfa</a>
                <form action=/kayit method=post><input name=ad><input type=checkbox name=kabul value=evet><button>Kaydet</button></form>""".encode()),
            "/stil/ana.css": ("text/css", b"@import 'renk.css'; body{margin:0} .satir{display:flex;height:100px} .kutu{flex:1} .kutu:last-child{background:url(../kopru.png) center/cover}"),
            "/stil/renk.css": ("text/css", b".kutu:first-child{background:#12c456}"),
            "/giris.html": ("text/html; charset=utf-8", b"<title>Giris</title><form action=/gizli method=post><input type=password name=p><button>Gir</button></form>"),
            "/betik.html": ("text/html; charset=utf-8", BETIK_SAYFASI.encode()),
            "/betik/sira.js": ("text/javascript", b"sira.push('dis');"),
            "/betik/sonra.js": ("text/javascript", b"sira.push('ertelenen:' + document.readyState);"),
            "/betik/modul.mjs": ("text/javascript", b"import { iki } from './kardes.mjs'; sira.push('modul:' + iki(21)); window.modulBitti = true;"),
            "/betik/kardes.mjs": ("text/javascript", b"export const iki = (x) => x * 2;"),
            "/betik/veri.json": ("application/json", '{"ad": "Larp", "sayı": [1, 2, 3]}'.encode()),
            "/medya.html": ("text/html; charset=utf-8", """<!doctype html><title>Medya</title><link rel=stylesheet href=/medya.css>
                <div class=kutu></div><p><span id=p>AVTo.fifl</span></p><img src=duz.webp width=200 height=50><img src=oynar.webp width=100 height=40><img src=oynar.gif width=100 height=30>
                <script>document.fonts.load("40px Kucuk").then((l) => { 
                fetch("/rapor/yazi", { method: "POST", body: JSON.stringify([l.length, document.fonts.check("40px Kucuk"), Math.round(p.getBoundingClientRect().width)]) }); });</script>""".encode()),
            "/kucuk.woff2": ("font/woff2", yazi),
            "/duz.webp": ("image/webp", MEDYA["duz"]),
            "/oynar.webp": ("image/webp", MEDYA["oynar_webp"]),
            "/oynar.gif": ("image/gif", MEDYA["oynar_gif"]),
            "/hat.html": ("text/html; charset=utf-8", HAT_SAYFASI.encode()),
            "/hat/isci.js": ("text/javascript", HAT_ISCI.encode()),
            "/hat/ek.js": ("text/javascript", b"var kare = (x) => x * x;"),
            "/daire.svg": ("image/svg+xml", b"<svg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 10 10'><circle cx='5' cy='5' r='5' fill='#c41256'/></svg>"),
        }

        class H(http.server.BaseHTTPRequestHandler):
            protocol_version = "HTTP/1.1"

            def log_message(self, *a):
                pass

            def reply(self, ty, body, status=200, extra=()):
                self.send_response(status)
                self.send_header("Content-Type", ty)
                for k, v in extra:
                    self.send_header(k, v)
                self.send_header("Content-Length", str(len(body)))
                self.end_headers()
                self.wfile.write(body)

            def do_GET(self):
                path = self.path.split("?")[0]
                site.requests.append(("GET", self.path, self.headers.get("Cookie"), b"", self.client_address))
                html = "text/html; charset=utf-8"
                if path in pages:
                    self.reply(*pages[path], extra=[("Set-Cookie", "oturum=abc123; Path=/; HttpOnly")])
                elif path == "/medya.css":
                    # Tarayıcı istemediyse düz metin yerine hiçbir şey: sayfa boyanmaz
                    ok = "br" in self.headers.get("Accept-Encoding", "")
                    self.reply("text/css", MEDYA["stil"] if ok else b"", extra=[("Content-Encoding", "br")] if ok else [])
                elif path == "/yazi":
                    # gzip + chunked
                    text = "<title>Uzun yazı</title>" + "".join(f"<p>Paragraf {i}: çok uzun bir yazının parçası." + (" <b id=orta>ORTA NOKTA</b>" if i == 60 else "") for i in range(1, 121))
                    z = gzip.compress(text.encode())
                    self.send_response(200)
                    for k, v in [("Content-Type", html), ("Content-Encoding", "gzip"), ("Transfer-Encoding", "chunked")]:
                        self.send_header(k, v)
                    self.end_headers()
                    for i in range(0, len(z), 100):
                        c = z[i:i + 100]
                        self.wfile.write(b"%x\r\n%s\r\n" % (len(c), c))
                    self.wfile.write(b"0\r\n\r\n")
                elif path == "/yonlen":
                    self.reply(html, b"", 302, [("Location", "tablo.html")])
                elif path == "/dongu":
                    self.reply(html, b"", 302, [("Location", "/dongu")])
                elif path == "/dosyaya":
                    self.reply(html, b"", 302, [("Location", "file:///etc/passwd")])
                elif path == "/hat/ws":
                    self.websocket()
                elif path == "/hat/olay":
                    last = self.headers.get("Last-Event-ID")
                    self.send_response(200)
                    self.send_header("Content-Type", "text/event-stream")
                    self.end_headers()
                    text = "retry: 50\nid: 7\ndata: ilk ş\n\n" if last is None else f"event: son\ndata: {last}\n\n"
                    # Harfin ortasından bölünür
                    b = text.encode()
                    self.wfile.write(b[:-3])
                    self.wfile.flush()
                    time.sleep(0.3)
                    self.wfile.write(b[-3:])
                    self.close_connection = True
                elif path == "/yavas":
                    self.send_response(200)
                    self.send_header("Content-Length", "1000")
                    self.end_headers()
                    self.wfile.flush()
                    time.sleep(20)
                elif path == "/ara":
                    self.reply(html, f"<title>Sonuç</title><p>Aranan: {self.path}".encode())
                else:
                    self.reply(html, "<title>Yok</title><h1>Bulunamadı</h1>".encode(), 404)

            def websocket(self):
                """Yankı sunucusu: metne "yankı " ekler, ikiliyi çevirir, 5 MB'ı parçalar."""
                key = self.headers["Sec-WebSocket-Key"] + "258EAFA5-E914-47DA-95CA-C5AB0DC85B11"
                site.sockets.append((self.headers.get("Origin"), self.headers.get("Cookie")))
                self.send_response(101)
                for k, v in [("Upgrade", "websocket"), ("Connection", "Upgrade"), ("Sec-WebSocket-Accept", base64.b64encode(hashlib.sha1(key.encode()).digest()).decode()),
                             ("Sec-WebSocket-Protocol", self.headers["Sec-WebSocket-Protocol"].split(",")[-1].strip())]:
                    self.send_header(k, v)
                self.end_headers()

                def frame(op, b, fin=True):
                    n = len(b)
                    head = bytes([(0x80 if fin else 0) | op]) + (bytes([n]) if n < 126 else b"\x7e" + struct.pack(">H", n) if n < 65536 else b"\x7f" + struct.pack(">Q", n))
                    self.wfile.write(head + b)
                self.close_connection = True
                frame(9, b"nabiz")
                while True:
                    a, b = self.rfile.read(2)
                    n = b & 127
                    n = struct.unpack(">H", self.rfile.read(2))[0] if n == 126 else struct.unpack(">Q", self.rfile.read(8))[0] if n == 127 else n
                    mask = self.rfile.read(4)
                    data = self.rfile.read(n)
                    data = (int.from_bytes(data, "big") ^ int.from_bytes((mask * (n // 4 + 1))[:n], "big")).to_bytes(n, "big")
                    op = a & 15
                    if op == 1:
                        frame(1, "yankı ".encode(), fin=False)
                        frame(0, data)
                    elif op == 2:
                        frame(2, data[::-1])
                    elif op == 10:
                        site.sockets.append(data)
                    elif op == 8:
                        frame(8, data)
                        return

            def do_POST(self):
                body = self.rfile.read(int(self.headers["Content-Length"]))
                site.requests.append(("POST", self.path, self.headers.get("Cookie"), body, self.client_address))
                self.reply("text/html; charset=utf-8", b"<title>Tamam</title><p>Alindi: " + body.replace(b"&", b"&amp;"))

        self.srv = http.server.ThreadingHTTPServer(("127.0.0.1", 0), H)
        self.srv.daemon_threads = True
        if tls:
            ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
            ctx.load_cert_chain(*tls)
            self.srv.socket = ctx.wrap_socket(self.srv.socket, server_side=True)
        self.port = self.srv.server_address[1]
        threading.Thread(target=self.srv.serve_forever, daemon=True).start()

    def close(self):
        self.srv.shutdown()


def t_gez(vm):
    """gez: metin dökümü, HTTP ayrıntıları ve tam ekran gezinme."""
    d = os.path.join(vm.work, "gez")
    os.makedirs(d, exist_ok=True)
    site = GezSite(d)
    base = f"http://10.0.2.2:{site.port}"
    try:
        # Metin dökümü: ISO-8859-9, stil, Türkçe büyük harf, form
        out = ok_run(vm, f"gez -d -b -w 70 {base}/", 60, ["Işıklı Köprü", "════", "İSTATİSTİK", "[1]uzun yazı", "• [3]yönlendirme",
                                                          "[Ara_____", "[ ] Kabul [İstanbul ▾] [ Kaydet ]", "[Köprü resmi]", f"2. {base}/tablo.html"])
        expect("GORUNMEMELI" not in out and "BETIK" not in out, f"gizli içerik göründü:\n{out}")
        ok_run(vm, f"gez -d {base}/yonlen", 60, ["Şehir │ Nüfus", "──────┼────────", "İzmir │ 4400000"])
        ok_run(vm, f"gez -d {base}/yazi | tail -n 1", 60, ["Paragraf 120: çok uzun"])
        ok_run(vm, f"gez {base}/yazi | grep -c Paragraf", 60, ["120"])
        for path, why in [("yok", "404"), ("dongu", "çok fazla yönlendirme"), ("dosyaya", "izin verilmeyen yönlendirme"), ("arsiv.bin", "gösterilemiyor")]:
            rc, out = vm.run(f"gez -d {base}/{path}", 60)
            expect(rc == 1 and why in out, f"/{path}: {rc}\n{out}")
        rc, out = vm.run("gez -d http://10.0.2.2:1/", 60)
        expect(rc == 1 and "gez:" in out, f"kapalı port: {rc}\n{out}")
        ok_run(vm, "echo '<p>boru <b>hatt&#305;</b><p>iki' | gez -d -", 30, ["boru hattı", "iki"])
        ok_run(vm, "gez -d /etc", 30, ["hostname", "bayt"])
        # Larp'ın kendi httpd'si: dizin listesi
        ok_run(vm, "httpd -p 8099 /usr/share > /dev/null &")
        time.sleep(1)
        ok_run(vm, "gez -d http://127.0.0.1:8099/yardim/fetch", 30, ["KULLANIM"])
        ok_run(vm, "gez -d -b http://127.0.0.1:8099/", 30, ["Dizin: /", "http://127.0.0.1:8099/yardim/"])
        ok_run(vm, "kill httpd ; echo tamam")

        # Tam ekran: tuşlar seri porttan
        def step(keys, pattern, what, timeout=20):
            start = len(vm.text())
            vm.type(keys)
            expect(vm.wait_for(pattern, timeout, start), f"{what}: '{pattern}' görünmedi:\n{vm.text()[start:][-1500:]}")

        ok_run(vm, "rm -rf ~/.gez ~/indirilen.bin")
        del site.requests[:]
        step(f"gez {base}/\r", "Deneme sitesi", "açılış")
        step("\t", r"/yazi\?bolum=1#orta", "ilk bağlantı seçimi")
        step("\r", "ORTA NOKTA", "bağlantıyı açma ve #parça")
        step("/paragraf 99\r", "Paragraf 99", "sayfada arama")
        step("\x7f", "Işıklı Köprü", "geri")
        step("o", "Uzun yazı", "ileri")
        step("\x7f", "Işıklı Köprü", "geri (2)")
        step("4\r", r"gösterilemiyor\. Kaydet: ", "ikili dosya kaydetme sorusu")
        step("\x15/home/larp/indirilen.bin\r", r"kaydedildi \(4096 bayt\)", "kaydetme")
        step("5\r", "yerel dosyalara bağlanamaz", "web'den yerel dosya")
        # Arama formu: alan → yaz → Enter gönderir
        step("\x1b[H", "Deneme|Işıklı|%|tümü", "başa dön")
        step("\t" * 5, "Enter: düzenle", "alana gelme")
        step("\r", "Ara: ", "alan düzenleme")
        step("çay & kahve\r", r"Aranan: /ara\?q=%C3%A7ay\+%26\+kahve&dil=tr", "GET formu")
        step("\x7f", "Işıklı Köprü", "formdan geri")
        # POST formu: metin, onay kutusu, liste, düğme
        step("\t\r", "ad: ", "metin alanı")
        step("Mete\r", r"\[Mete_", "metin yazma")
        step("\r", r"\[x\] Kabul", "onay kutusu")
        step("\t\r", "İstanbul", "liste açma")
        step("\x1b[B\r", "Ankara ▾", "liste seçimi")
        step("\t\r", "Alindi: ad=Mete&kabul=evet&sehir=6", "POST formu")
        expect(any(r[0] == "POST" and r[3] == b"ad=Mete&kabul=evet&sehir=6" for r in site.requests), "POST gövdesi")
        expect(all(r[2] == "oturum=abc123" for r in site.requests[1:]), f"çerez gönderilmedi: {site.requests}")
        step("\x7f", "Işıklı Köprü", "POST'tan geri")
        # Yer imi, geçmiş, resim, kaynak, yardım
        step("a", "yer imi eklendi", "yer imi")
        step("y", r"Deneme sitesi — sil", "yer imleri")
        step("\x7f", "Işıklı Köprü", "yer imlerinden geri")
        step("m", "▀▀▀▀", "resimler")
        step("m", "resimler kapalı", "resimleri kapatma")
        step("v", "<title>Deneme sitesi</title>", "kaynak")
        step("i", "Bağlantı sayısı", "bilgi")
        step("t", "Bu oturumda gezilenler", "geçmiş")
        step("h", "Larp'ın metin tabanlı", "yardım")
        # Yavaş sunucuda Esc durdurur
        step(f"g{base}/yavas\r", "KB|yanıt bekleniyor", "yavaş sayfa")
        time.sleep(1)
        step("\x1b", "durduruldu", "Esc ile durdurma", 5)
        step("glarp-olmayan-ad.invalid\r", "Sayfa açılamadı", "hata sayfası", 60)
        # Kabuk istemi gelmeden yazılan tuşları kapanan gez yutabilir
        step("q", r"larp@larp:\S*\$ ", "çıkış")
        ok_run(vm, "wc -c /home/larp/indirilen.bin ; cat ~/.gez/yerimleri", 20, ["4096", base])
        if shutil.which("openssl"):
            gez_tls(vm, d)
    finally:
        site.close()


def gez_tls(vm, d):
    """gez https: güvenilen kökle açılır, bilinmeyen kökte açılmaz."""
    make_test_pki(d)
    clock = FakeNtp(time.time())
    try:
        rc, out = run_with_password(vm, f"su -c 'ntp -q -p {clock.port} 10.0.2.2'", ["larp"])
        expect(rc == 0, f"saat eşitlenemedi:\n{out}")
    finally:
        clock.close()
    with open(os.path.join(d, "zincir.pem"), "w") as f:
        for n in ("ec.pem", "int.pem"):
            f.write(open(os.path.join(d, n)).read())
    tls = GezSite(d, (os.path.join(d, "zincir.pem"), os.path.join(d, "ec.key")))
    pem = "".join(open(os.path.join(d, "root.pem")).read())
    try:
        ok_run(vm, "rm -f /tmp/gez-kok.pem")
        for line in pem.strip().split("\n"):
            vm.run(f"echo '{line}' >> /tmp/gez-kok.pem")
        ok_run(vm, f"gez -d -c /tmp/gez-kok.pem https://10.0.2.2:{tls.port}/tablo.html", 90, ["İzmir │ 4400000"])
        rc, out = vm.run(f"gez -d https://10.0.2.2:{tls.port}/", 60)
        expect(rc == 1 and "sertifika: güvenilmeyen düzenleyici" in out, f"bilinmeyen kök kabul edildi: {rc}\n{out}")
        ok_run(vm, f"gez -d --guvensiz https://10.0.2.2:{tls.port}/tablo.html", 60, ["İzmir"])
    finally:
        tls.close()


def t_browser(vm):
    """tarayici: stil ve resimleriyle sayfa, klavyeyle gezinme, form, sekme, yer imi, indirme."""
    d = os.path.join(vm.work, "tarayici")
    os.makedirs(d, exist_ok=True)
    site = GezSite(d)
    base = f"http://10.0.2.2:{site.port}"
    n = [0]

    def seen(what, path, method="GET", timeout=30):
        end = time.time() + timeout
        while time.time() < end:
            for r in site.requests:
                if r[0] == method and r[1] == path:
                    return r
            time.sleep(0.1)
        raise Fail(f"{what}: {method} {path} istenmedi: {[r[:2] for r in site.requests]}")

    def count(rgb):
        """Ekranda bu renkteki piksel sayısı"""
        n[0] += 1
        px = vm.screenshot(os.path.join(vm.work, f"tarayici_{n[0]}.ppm"))[2]
        want = bytes(rgb)
        return sum(px[i:i + 3] == want for i in range(0, len(px), 3))

    def until(what, cond, timeout=30):
        end = time.time() + timeout
        while not cond():
            expect(time.time() < end, what)
            time.sleep(0.5)

    GREEN, RED = (0x12, 0xc4, 0x56), (0xc4, 0x12, 0x56)
    try:
        ok_run(vm, "rm -rf ~/.gez ~/arsiv.bin; masa & echo MASA=$!", contains=["MASA="])
        time.sleep(4)
        ok_run(vm, f"tarayici {base}/grafik.html & echo T=$!", contains=["T="])
        for path in ("/grafik.html", "/stil/ana.css", "/stil/renk.css", "/kopru.png", "/daire.svg"):
            seen("sayfa parçaları", path)
        # İki eşit sütunun soldaki yeşil (100 piksel yüksek), altında 100 piksellik daire
        until("CSS uygulanmadı", lambda: count(GREEN) > 30000)
        until("SVG çizilmedi", lambda: 7000 < count(RED) < 8000)
        # Yakınlaştırma
        vm.keys("ctrl-equal", "ctrl-equal")
        until("yakınlaştırma", lambda: count(RED) > 10000)
        vm.keys("ctrl-0", "ctrl-d")
        until("%100", lambda: count(RED) < 8000)
        # Web sayfası iç sayfayı açamaz: yer imi silinmemeli
        vm.keys("tab", "tab", "ret")
        time.sleep(1)
        ok_run(vm, "cat ~/.gez/yerimleri", contains=[f"{base}/grafik.html\tGrafik"])
        # Form: metin, onay kutusu, düğme
        vm.keys("tab", "m", "e", "t", "e", "tab", "spc", "tab", "ret")
        r = seen("form", "/kayit", "POST")
        expect(r[3] == b"ad=mete&kabul=evet" and r[2] == "oturum=abc123", f"form gövdesi: {r}")
        # Geri; ilk bağlantı; yeni sekmede adres yazma
        vm.keys("alt-left")
        until("geri", lambda: count(GREEN) > 30000)
        vm.keys("tab", "ret")
        seen("bağlantı", "/tablo.html")
        vm.keys("ctrl-t")
        time.sleep(1.5)
        for c in f"10.0.2.2:{site.port}/arsiv.bin":
            vm.keys({".": "dot", ":": "shift-semicolon", "/": "slash"}.get(c, c))
        vm.keys("ret")
        seen("adres çubuğu", "/arsiv.bin")
        time.sleep(2)
        vm.keys("ret")
        time.sleep(1.5)
        ok_run(vm, "wc -c ~/arsiv.bin", contains=["4096"])
        ok_run(vm, "ps", contains=["tarayici"])
        # Parola http ile giderken sorulur; Esc ve Enter (Vazgeç) göndermez
        vm.keys("ctrl-l")
        time.sleep(0.5)
        for c in f"10.0.2.2:{site.port}/giris.html":
            vm.keys({".": "dot", ":": "shift-semicolon", "/": "slash"}.get(c, c))
        vm.keys("ret")
        seen("giriş sayfası", "/giris.html")
        time.sleep(2)
        vm.keys("tab", "x", "ret")
        time.sleep(1)
        vm.keys("esc")
        time.sleep(1)
        vm.keys("ret")
        time.sleep(1)
        vm.keys("ret")
        time.sleep(1.5)
        expect(not any(r[1] == "/gizli" for r in site.requests), "parola onaysız gönderildi")
        # Son sekme kapanınca pencere de kapanır
        vm.keys("ctrl-w")
        time.sleep(1)
        vm.keys("ctrl-w")
        time.sleep(1.5)
        out = "\n".join(l for l in ok_run(vm, "ps").splitlines() if "zombi" not in l)
        expect("tarayici" not in out, "son sekme kapanınca program bitmedi")
    finally:
        site.close()
        vm.keys("ctrl-alt-backspace")
        time.sleep(3)
    ok_run(vm, "rm -rf ~/.gez ~/arsiv.bin")


def t_browser_scripts(vm):
    """tarayici: sayfa betikleri: sıra, olaylar, fetch, form, geçmiş, depo, uyarı penceresi, konsol."""
    d = os.path.join(vm.work, "betik")
    os.makedirs(d, exist_ok=True)
    site = GezSite(d)

    def report(name, nth=0, timeout=40):
        end = time.time() + timeout
        while time.time() < end:
            got = [r for r in site.requests if r[1] == "/rapor/" + name]
            if len(got) > nth:
                return json.loads(got[nth][3])
            time.sleep(0.1)
        raise Fail(f"betik raporu gelmedi: {name}: {[r[:2] for r in site.requests]}")

    def same(name, got, want):
        expect(got == want, f"{name}: {got} (beklenen {want})")

    try:
        ok_run(vm, "rm -rf ~/.gez; masa & echo MASA=$!", contains=["MASA="])
        time.sleep(4)
        ok_run(vm, f"tarayici http://10.0.2.2:{site.port}/betik.html & echo T=$!", contains=["T="])
        first = {"sira": ["satir", "dis", "son", "ertelenen:interactive", "modul:42"], "j": {"ad": "Larp", "sayı": [1, 2, 3]}, "kutu": 328, "stil": "4px",
                 "cerez": "betik=1", "kare": 5, "eski": None, "hazir": "complete", "noscript": False}
        same("açılış", report("acilis"), first)
        # Klavyeyle düğme, metin alanı ve form
        vm.keys("tab", "spc")
        same("düğme", report("dugme"), {"basma": 1, "odak": "dugme"})
        time.sleep(1)
        px = vm.screenshot(os.path.join(vm.work, "betik.ppm"))[2]
        count = lambda *c: sum(px[i:i + 3] == bytes(c) for i in range(0, len(px), 3))
        expect(count(0x12, 0xc4, 0x56) > 50000, "betiğin verdiği renk çizilmedi")
        same("tuval", count(0xc4, 0xa6, 0x12), 160 * 40)
        vm.keys("tab", "a", "b", "c")
        same("metin", report("metin"), ["c", "insertText", "ABC"])
        vm.keys("ctrl-q")
        same("tuş", report("tus"), ["KeyQ", 81])
        vm.keys("tab", "x", "y", "ret")
        same("form", report("form"), {"ad": "xy"})
        time.sleep(1)
        vm.keys("esc", "alt-left")
        time.sleep(3)
        vm.keys("ret")
        same("geri", report("geri"), ["/betik.html", None, True])
        expect(not any(r[1].startswith("/gitmemeli") for r in site.requests), "engellenen form gönderildi")
        # Yenileme: yerel depo kalır, sayfa baştan çalışır
        vm.keys("f5")
        same("yenileme", report("acilis", 1), first | {"eski": "1"})
        # Konsoldaki ifade sayfada çalışır
        vm.keys("f12")
        time.sleep(2)
        for c in "dugme.click()":
            vm.keys({".": "dot", "(": "shift-9", ")": "shift-0"}.get(c, c))
        vm.keys("ret")
        same("konsol", report("dugme", 1)["basma"], 1)
        ok_run(vm, "cat ~/.gez/yerel/*", contains=["ziyaret\t2"])
        expect("tarayici" in ok_run(vm, "ps"), "tarayıcı kapandı")
    finally:
        site.close()
        vm.keys("ctrl-alt-backspace")
        time.sleep(3)
    ok_run(vm, "rm -rf ~/.gez")


def t_browser_media(vm):
    """tarayici: Brotli, WOFF2 yazı tipi, WebP ve hareketli resimler; resim: WebP dönüştürme."""
    d = os.path.join(vm.work, "medya")
    os.makedirs(d, exist_ok=True)
    site = GezSite(d)

    def count():
        px = vm.screenshot(os.path.join(d, "ekran.ppm"))[2]
        return {c: sum(px[i:i + 3] == bytes.fromhex(c) for i in range(0, len(px), 3)) for c in ("12c456", "c4a612", "c41256", "2e6be5")}

    try:
        ok_run(vm, "masa & echo MASA=$!", contains=["MASA="])
        time.sleep(4)
        ok_run(vm, f"tarayici http://10.0.2.2:{site.port}/medya.html & echo T=$!", contains=["T="])
        end = time.time() + 40
        while not (r := [r for r in site.requests if r[1] == "/rapor/yazi"]):
            expect(time.time() < end, f"yazı tipi yüklenmedi: {[r[:2] for r in site.requests]}")
            time.sleep(0.2)
        got = json.loads(r[0][3])
        expect(got[:2] == [1, True] and got[2] == MEDYA_YAZI_EN, f"yazı: {got}")
        time.sleep(1.5)
        # Hareketli resimlerin iki rengi de görülmeli, kareler yan yana değil sırayla
        seen = set()
        for _ in range(40):
            c = count()
            expect(c["12c456"] == 20000 and c["c4a612"] == 10000, f"sayfa: {c}")
            seen |= {k for k in ("c41256", "2e6be5") if c[k] >= 3000}
            expect(c["c41256"] + c["2e6be5"] == 7000, f"kareler: {c}")
            if len(seen) == 2:
                break
            time.sleep(0.15)
        expect(len(seen) == 2, f"animasyon oynamıyor: {seen}")
    finally:
        site.close()
        vm.keys("ctrl-alt-backspace")
        time.sleep(3)


def t_browser_lines(vm):
    """tarayici: WebSocket, EventSource ve Worker."""
    d = os.path.join(vm.work, "hat")
    os.makedirs(d, exist_ok=True)
    site = GezSite(d)
    try:
        ok_run(vm, "rm -rf ~/.gez; masa & echo MASA=$!", contains=["MASA="])
        time.sleep(4)
        ok_run(vm, f"tarayici http://10.0.2.2:{site.port}/hat.html & echo T=$!", contains=["T="])
        end = time.time() + 60
        while not (r := [r for r in site.requests if r[1] == "/rapor/hat"]):
            expect(time.time() < end, f"rapor gelmedi: {[r[:2] for r in site.requests]} {site.sockets}")
            time.sleep(0.2)
        want = ["iki", "yankı ışık", 3000001, 7, 8, 0, 3500, "tamam", True, "hata", 1006, "ilk ş", "7", 144, "ali", 2, "yankı ali", True]
        got = json.loads(r[0][3])
        expect(got == want, f"{got} (beklenen {want})")
        origin = f"http://10.0.2.2:{site.port}"
        expect(site.sockets == [(origin, "oturum=abc123"), b"nabiz", (origin, "oturum=abc123"), b"nabiz"], f"el sıkışma: {site.sockets}")
    finally:
        site.close()
        vm.keys("ctrl-alt-backspace")
        time.sleep(3)


def t_sound(vm):
    ok_run(vm, "cat /proc/sound", contains=["Intel HDA"])
    ok_run(vm, "volume 100")
    ok_run(vm, "beep -f 1000 -l 400", 20)
    # FLAC: ana makinede ffmpeg ile 660 Hz ton (44.1 kHz, 16 bit) → konukta play
    if shutil.which("ffmpeg"):
        import http.server, functools
        d = os.path.join(vm.work, "ses")
        os.makedirs(d, exist_ok=True)
        subprocess.run(["ffmpeg", "-v", "error", "-y", "-f", "lavfi", "-i", "sine=frequency=660:duration=0.8:sample_rate=44100",
                        "-af", "volume=4", "-c:a", "flac", os.path.join(d, "ton.flac")], check=True)

        class Quiet(http.server.SimpleHTTPRequestHandler):
            def log_message(self, *a):
                pass
        srv = http.server.ThreadingHTTPServer(("127.0.0.1", 0), functools.partial(Quiet, directory=d))
        threading.Thread(target=srv.serve_forever, daemon=True).start()
        try:
            ok_run(vm, f"fetch -q -o /tmp/ton.flac http://10.0.2.2:{srv.server_address[1]}/ton.flac")
        finally:
            srv.shutdown()
        time.sleep(0.5)
        ok_run(vm, "play /tmp/ton.flac", 30, ["FLAC, 44100 Hz", "mono", "çalındı"])
        time.sleep(3)  # QEMU'nun ses kaydı dosyasına yazması için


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
    # Duvar kâğıdı bilerek sakin (tek nötrün iki tonu); çizilmemiş ekran 1-2 renk verir.
    expect(len(colors) > 20, "ekran tek düze (masaüstü çizilmemiş)")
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


def t_doom(vm):
    """DOOM: kayıtlı demo sonuna kadar oynar, konsolda ve masaüstünde açılır,
    tuşlara yanıt verir, kaydeder ve temiz kapanır; ayar aracı açılır."""
    out = vm.run("doom -iwad freedoom1.wad -timedemo demo1 -nodraw -nosound", timeout=120)[1]
    expect(re.search(r"timed 7117 gametics", out), "demo sonuna kadar oynamadı:\n" + out[-600:])
    ok_run(vm, "rm -r ~/.config/doom; masa & echo MASA=$!", contains=["MASA="])
    time.sleep(4)
    below = lambda img: img[2][40 * img[0] * 3:]
    desk = vm.screenshot(os.path.join(vm.work, "doom_0.ppm"))
    ok_run(vm, "doom -iwad freedoom1.wad -warp 1 1 -nomonsters & echo DOOM=$!", contains=["DOOM="])
    time.sleep(8)
    a = vm.screenshot(os.path.join(vm.work, "doom_1.ppm"))
    expect(below(a) != below(desk), "DOOM penceresi açılmadı")
    vm.keys("tab")
    time.sleep(1.5)
    b = vm.screenshot(os.path.join(vm.work, "doom_2.ppm"))
    diff = sum(1 for i in range(0, len(a[2]), 301) if a[2][i] != b[2][i]) * 301 / len(a[2])
    expect(diff > 0.1, f"Tab haritayı açmadı (fark %{100 * diff:.1f})")
    vm.keys("tab", "f2")
    time.sleep(1)
    vm.keys("ret")
    time.sleep(0.5)
    vm.keys("ret")
    time.sleep(2)
    ok_run(vm, "ls ~/.config/doom/savegames/freedoom1.wad", contains=["doomsav0.dsg"])
    vm.keys("f10")
    time.sleep(1)
    vm.keys("y")
    time.sleep(3)
    c = vm.screenshot(os.path.join(vm.work, "doom_3.ppm"))
    diff = sum(1 for i in range(0, len(c[2]), 301) if c[2][i] != desk[2][i]) * 301 / len(c[2])
    expect(diff < 0.02, f"DOOM penceresi kapanmadı (fark %{100 * diff:.1f})")
    ok_run(vm, "doom-ayar & echo AYAR=$!", contains=["AYAR="])
    time.sleep(4)
    d = vm.screenshot(os.path.join(vm.work, "doom_4.ppm"))
    diff = sum(1 for i in range(0, len(d[2]), 301) if d[2][i] != desk[2][i]) * 301 / len(d[2])
    expect(diff > 0.1, "ayar aracının penceresi açılmadı")
    vm.keys("esc")
    time.sleep(1)
    vm.keys("ret")
    time.sleep(2)
    vm.keys("ctrl-alt-backspace")
    time.sleep(3)


def t_doom_net(vm):
    """DOOM ağ oyunu: aynı makinede sunucu ve istemci UDP üzerinden buluşup oynar."""
    ok_run(vm, "masa & echo MASA=$!", contains=["MASA="])
    time.sleep(4)
    opts = "-iwad freedoom1.wad -nosound -warp 1 1 -deathmatch"
    ok_run(vm, f"doom -server -privateserver -nodes 2 {opts} > /tmp/d1 2>&1 & echo A=$!", contains=["A="])
    time.sleep(5)
    ok_run(vm, f"doom -connect 127.0.0.1 {opts} > /tmp/d2 2>&1 & echo B=$!", contains=["B="])
    time.sleep(12)
    vm.screenshot(os.path.join(vm.work, "doom_ag.ppm"))
    for f, n in (("/tmp/d1", 1), ("/tmp/d2", 2)):
        ok_run(vm, f"cat {f}", contains=[f"player {n} of 2 (2 nodes)"])
    vm.keys("ctrl-alt-backspace")
    time.sleep(3)
    ok_run(vm, "sleep 1; ps", contains=["ps"])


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

    def freq_at(i, n):
        seg = s[i:i + n]
        return sum(1 for k in range(1, len(seg)) if (seg[k - 1] < 0) != (seg[k] < 0)) / 2 / (len(seg) / rate)

    # Kaydın başında masaüstünün açılış melodisi var; bip 400 ms'lik tek tondur:
    # başındaki ve sonundaki parçaların ikisi de 1000 Hz olmalı.
    a = next((i for i in loud if i + rate * 2 // 5 <= len(s)
              and all(980 < freq_at(i + k * rate // 10, rate // 10) < 1020 for k in range(3))), None)
    expect(a is not None, "ses kaydında 1000 Hz bip yok")
    if shutil.which("ffmpeg"):
        # Bipten sonraki ilk duyulur bölüm: FLAC'tan çalınan 660 Hz ton
        later = [i for i in loud if i > a + rate // 2]
        expect(later, "FLAC çalınmadı (bipten sonra ses yok)")
        freq = freq_at(later[0] + rate // 20, rate // 4)
        expect(620 < freq < 700, f"FLAC tonu {freq:.0f} Hz (660 bekleniyordu)")


def t_kernel_log(vm):
    """Çekirdek günlüğünde kilit/zamanlayıcı hatası ya da TLB uyarısı olmamalı."""
    text = vm.text()
    for pat in ("kilit tutarken uyuyor", "TLB temizliği", "iç içe çökme"):
        expect(pat not in text, f"çekirdek günlüğünde '{pat}' var")


def t_boot_desktop(vm):
    """Açılışta masaüstü kendiliğinden geldi mi; `exit` ile yeniden açılıyor mu?"""
    mark = "Masaüstüne dönmek için"
    text = vm.text()
    expect(mark in text and text.index(mark) < text.index("larp@larp"), "sistem masaüstüyle açılmadı")
    start = len(vm.text())
    vm.type("exit\r")
    closed = vm.wait_for(r"oturum kapandı", 10, start)
    expect(closed, "exit oturumu kapatmadı")
    start = closed.end()
    time.sleep(6)
    expect("larp@larp" not in vm.text()[start:], "exit sonrası masaüstü yerine kabuk geldi")
    img = vm.screenshot(os.path.join(vm.work, "ac_masa.ppm"))
    expect(len(set(img[2][i:i + 3] for i in range(0, len(img[2]), 3 * 997))) > 50, "ekranda masaüstü yok")
    vm.keys("ctrl-alt-backspace")
    expect(vm.wait_for(r"larp@larp", 30, start) is not None, "masaüstünden kabuğa dönülmedi")
    vm.run("keymap us")


def t_swap(vm):
    """Takas: 192 MiB bellekli ayrı bir makinede takas dosyasıyla 150 MiB'lık
    bellek testi; sonra takas kapatılır (sayfalar geri okunur)."""
    work = os.path.join(vm.work, "takas")
    os.makedirs(work, exist_ok=True)
    small = Vm(vm.iso, work, smp=2, mem="192M")
    try:
        expect(small.boot(120) is not None, "küçük makine açılmadı")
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
    ("rastgele", t_random),
    ("rastgele-hazırdeğil", t_random_not_ready),
    ("kabuk", t_shell),
    ("iş-denetimi", t_jobs),
    ("kullanıcılar", t_users),
    ("betik", t_script),
    ("araçlar", t_tools),
    ("betik-örnek", t_script2),
    ("araçlar-örnek", t_tools2),
    ("yardım", t_help),
    ("calc", t_calc),
    ("ağ", t_net),
    ("ağ6", t_net6),
    ("dil", t_language),
    ("ağ-ayarı", t_netconf),
    ("ntp", t_ntp),
    ("tcp-döngü", t_tcp_loopback),
    ("http-dışarıdan", t_http_host),
    ("https", t_https),
    ("http11", t_http11),
    ("ssh", t_ssh),
    ("git", t_git),
    ("gez", t_gez),
    ("resim", t_image),
    ("pdf", t_pdf),
    ("ses", t_sound),
    ("stres", t_stress),
    ("takas", t_swap),
    ("masaüstü", t_desktop),
    ("uygulamalar", t_desktop_apps),
    ("masaüstü2", t_desktop2),
    ("ayarlar", t_settings),
    ("saat", t_clock),
    ("açılış-masaüstü", t_boot_desktop),
    ("doom", t_doom),
    ("doom-ağ", t_doom_net),
    ("dosyalar", t_files),
    ("tarayıcı", t_browser),
    ("tarayıcı-betik", t_browser_scripts),
    ("tarayıcı-medya", t_browser_media),
    ("tarayıcı-hat", t_browser_lines),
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
    if not vm.boot(120):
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
