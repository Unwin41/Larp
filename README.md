# Larp

[English](README.en.md) · [Mimari belgeler](docs/) (İngilizce) · [Geliştirme planı](PLAN.md)

x86_64 PC'ler için Rust ile sıfırdan yazılmış bir işletim sistemi. Kendi
çekirdeği, sürücüleri, dosya sistemleri, TCP/IP yığını, TLS istemcisi, kabuğu,
metin editörü ve pencereli bir grafik masaüstü vardır. Hazır bir işletim
sistemi çekirdeği ya da altyapısı kullanılmaz. Depodaki kodun dışından gelen
parçalar [Üçüncü taraf parçalar](#üçüncü-taraf-parçalar) bölümünde listelidir.

![Larp tanıtımı: açılış, masaüstü, C derleme ve tarayıcı](docs/screenshots/larp-demo.gif)

## Hemen dene

Derlemeden denemek için [son sürümün](https://github.com/Unwin41/Larp/releases/latest)
hazır ISO'sunu (60 MB) QEMU'da açın:

```sh
curl -LO https://github.com/Unwin41/Larp/releases/download/v1.1.0/larp-v1.1.0.iso
qemu-system-x86_64 -M q35 -cpu max -m 1G -smp 2 -cdrom larp-v1.1.0.iso -nic user,model=e1000e
```

Grafik masaüstü kendiliğinden açılır. Linux'ta `-accel kvm` eklemek sistemi
hızlandırır. Yalnızca metin konsolu için önyükleme menüsünden "metin konsolu"nu
seçin.

## DOOM

![Larp'ta DOOM: menüden açılış, oyun ve ağ üzerinden iki kişilik oyun](docs/screenshots/larp-doom.gif)

Evet, DOOM çalışıyor. Masaüstündeki simgeden ya da `doom` yazarak açılır; satın
alınacak bir şey yoktur, ücretsiz [Freedoom](https://freedoom.github.io) içeriği
ISO'yla gelir. Müzik ve ses, tam ekran, kayıt, 60 kare hızı ve ağ üzerinden dört
kişilik oyun desteklenir. Sende asıl oyun varsa `doom.wad` dosyasını
`~/.config/doom` dizinine koy. Ayrıntılar: `yardim doom` ve
[taşıma notları](userspace/ports/doom/LARP.md).

## Ekran görüntüleri

![Larp masaüstü](docs/screenshots/desktop-network.png)

| | |
|---|---|
| ![Dosya yöneticisi](docs/screenshots/desktop.png) | ![Uygulamalar](docs/screenshots/desktop-apps.png) |
| ![Kabuk](docs/screenshots/shell.png) | ![Editör](docs/screenshots/editor.png) |
| ![Grafik tarayıcı](docs/screenshots/browser-graphical.png) | ![Metin tarayıcısı](docs/screenshots/browser.png) |

Çekirdek yaklaşık 35 500, kullanıcı alanı yaklaşık 72 000 satır Rust (boş
satırlar ve yorumlar dahil; taşınan Lua, TinyCC ve DOOM C kaynakları sayılmaz) ·
117 Rust programı · 93 sistem çağrısı

## Özellikler

**Çekirdek**
- UEFI ve BIOS'tan açılış (Limine), higher-half çekirdek, W^X, NX/SMEP/SMAP/UMIP, ASLR
- Buddy + slab ayırıcılar, kendi sayfa tabloları, talep üzerine sayfalama, takas (bölüm ya da dosya), PAT (write-combining framebuffer)
- SMP: tüm çekirdekler, kesilebilir çekirdek, işlemci başına kuyruklu ve öncelikli zamanlayıcı, IPI'ler
- ACPI: tablolar ve AML yorumlayıcısı (güç düğmesi, kapak, pil), Local/I/O APIC, HPET/TSC saat, RTC
- Ring 3 süreçler ve iş parçacıkları, sinyaller, iş denetimi, borular, `poll`, sözde terminaller (PTY), yerel soketler, paylaşılan bellek
- Kullanıcılar ve izinler: uid/gid, dosya kipleri, setuid, `login`, `su`, `passwd`
- Panik ekranı: yazmaç dökümü, sembollü yığın izi

**Dosya sistemleri ve depolama**
- VFS; ramfs (kök ve `/tmp`), initramfs (tar), devfs, procfs (`/proc/net`, `/proc/sound`, `/proc/tasks`...)
- ext2 okuma/yazma (izinler, sembolik ve sabit bağlar), FAT32 okuma/yazma (uzun adlar, Türkçe karakterler)
- MBR/GPT bölümleri, otomatik bağlama (`/mnt/<disk>`), 4 KiB geri-yazmalı blok önbelleği, ext2 için sayfa önbelleği
- AHCI (SATA), NVMe, virtio-blk, USB yığın depolama (sıcak takma)
- `kur` (Larp'ı diske kurar), `bolum` (GPT bölümleme), `mkfs`, `mkswap`, `swapon`, `swapoff`

**Ağ**
- Sürücüler: Intel e1000/e1000e (8254x, 82574, 82579, I217/I218/I219), Realtek RTL8111/8168/8169/8136, virtio-net
- Ethernet, ARP, IPv4, IPv6 (komşu bulma, SLAAC, MLDv2), ICMP, UDP, TCP (yeniden/hızlı yeniden gönderim, SACK, CUBIC, pencere ölçekleme), yerel döngü
- DHCP ile otomatik ya da elle adres (`/etc/ag`), önbellekli DNS çözücü, açılışta NTP ile saat eşitleme
- TLS 1.3 ve 1.2 istemcisi (X25519/P-256, ChaCha20-Poly1305, AES-GCM, ECDSA/RSA sertifika zinciri, OCSP zımbalama, oturum sürdürme, Mozilla kökleri)
- `gez`: metin tabanlı web tarayıcısı (HTTPS, tablolar, formlar, çerezler, yer imleri, terminalde resimler)
- `tarayici`: masaüstü için grafik web tarayıcısı; kendi CSS ve yerleşim motoru (flex, grid, tablo, yüzen kutular, medya sorguları, değişkenler), web yazı tipleri (WOFF2), PNG/JPEG/WebP/GIF/SVG resimler, Brotli, sekmeler, formlar, yer imleri, geçmiş, indirme, sayfada arama, yakınlaştırma; sayfaların JavaScript'i bu proje için yazılmış motorla çalışır ([ayrıntılar](docs/javascript.md))
- Araçlar: `ifconfig`, `ping`, `host`, `fetch` (HTTP ve HTTPS), `nc`, `httpd` (web sunucusu, CGI benzeri betikler), `netstat`, `ntp`
- SSH: istemci (`ssh`, `scp`, port yönlendirme) ve sunucu (`sshd`, SFTP); OpenSSH ile iki yönde de sınanır. Ed25519, ECDSA ve RSA anahtarları, ChaCha20-Poly1305 ve AES-GCM
- `git`: kopyalama, işleme, dallar, birleştirme, `rebase`, `stash`, https ve ssh üzerinden `fetch`/`push`. Depo biçimi git'le aynıdır; her değişiklikte gerçek git'le yan yana sınanır

**Ses**
- Intel HD Audio: codec keşfi, çıkış yolu kurma, jak algılama, HDMI/DP çıkışları, 48 kHz/16 bit stereo DMA, çok programlı karıştırma
- `play` (WAV; her örnekleme hızı ve bit derinliği), `beep`, `volume`; masaüstünde açılış sesi ve ses simgesi

**Giriş**
- PS/2 klavye ve fare (tekerlek), USB (xHCI ve EHCI, hub'lar) üzerinden HID klavye/fare
- Türkçe ve İngilizce arayüz: Ayarlar > Dil ve Klavye, `sistemayar dil en`, tek program için `LANG=en komut` ya da önyükleme menüsünden "Larp (English)"
- Türkçe Q ve ABD klavye düzenleri (`keymap tr` / `keymap us`)

**Kullanıcı alanı**
- `lsh` kabuğu: satır düzenleme, geçmiş, Tab tamamlama, `|`, `>`, `>>`, `<`, `2>&1`, `&&`, `||`, iş denetimi (Ctrl+Z, `jobs`, `fg`, `bg`), değişkenler, joker karakterler
- Betik dili: `if`/`elif`/`else`, `while`/`until`, `for`, `case`, işlevler (`local`, `return`), `$(...)`, `$((...))`, parametre işlemleri, heredoc, `read`, `printf`, `test`/`[`, `set -e/-x/-u`
- `edit` (sözdizimi renklendirme, arama/değiştirme, geri alma), `less`, `top`
- Araçlar: `ls`, `cat`, `cp`, `mv`, `rm`, `grep`, `find`, `sort`, `sed`, `diff`, `cut`, `tr`, `xargs`, `tar`, `gzip`/`gunzip`, `watch`, `ps`, `kill`, `nice`, `df`, `mount`, `lspci`, `lsblk`, `dmesg`, `calc`, `larpfetch`...
- `yardim`: Türkçe ve İngilizce kılavuz sayfaları (`yardim tar`, `yardim -k disk`)
- `liblarp`: programlar için Rust standart kütüphanesi (dosya, süreç, iş parçacığı, terminal, ağ, ses, matematik)
- C kütüphanesi (`liblarp-c`), `tools/larp-cc` çapraz derleyicisi, Lua 5.4 ve TinyCC: C programları Larp üzerinde derlenip çalışır
- `<larp/pencere.h>`: C programları için pencere, klavye, fare ve ses (örnek: `/usr/share/c/plazma.c`)
- `doom`, `doom-ayar`: DOOM (Crispy Doom) ve ayar aracı

**Grafik masaüstü (`masa`)**
- Hasar takipli birleştirici, kenar yumuşatmalı çizim, gölgeli ve yuvarlak köşeli pencereler
- Sürükleme, boyutlandırma, büyütme/küçültme, Alt+Tab, Alt+F4, Ctrl+Alt+T, başlat menüsü, görev çubuğu
- Uygulamalar ayrı süreçtir ve masaüstüyle paylaşılan bellek + yerel soket üzerinden konuşur; biri çökerse masaüstü ayakta kalır
- Terminal (VT100), Dosyalar, Tarayıcı, Not Defteri, Resim, PDF Okuyucu, Müzik (WAV, FLAC), Saat, Ekran Görüntüsü, Ayarlar, Sistem İzleyici, Hesap Makinesi
- Dört sanal masaüstü, pencere yaslama, kilit ekranı, pano, sürükle-bırak, bildirimler (`bildir`)
- `pdf`: PDF okuyucu; kendi çizicisi (saydamlık, renk geçişleri, gömülü yazı tipleri, JPEG 2000, JBIG2, parolalı belgeler), metin seçme ve arama, içindekiler, bağlantılar, tam ekran. Terminalden metin ve PNG çıkarır
- `gui` kütüphanesi: çizim, TrueType yazı, resim çözücüler (PNG, JPEG, WebP, GIF, SVG, BMP) ve bileşenler

## Derleme ve çalıştırma

Gerekenler: `rustup`, `make`, `git`, `xorriso`, `python3`, bir C derleyicisi,
`clang`, `lld`, `llvm`, `qemu-system-x86_64` ve UEFI için OVMF.

```sh
# Ubuntu / Debian
sudo apt install make git xorriso mtools gcc clang lld llvm python3 python3-pil qemu-system-x86 ovmf

make run          # QEMU'da UEFI ile çalıştır (pencere, ses, ağ)
make run-bios     # BIOS ile çalıştır
make run-headless # pencere yok, seri çıktı terminalde
make release      # optimize derleme (gerçek donanım için önerilir)
make unit         # ana makinede birim testleri
make test         # QEMU'da otomatik testler
```

Doğru Rust nightly sürümü `rust-toolchain.toml` ile otomatik kurulur; Limine
ilk derlemede `build/` klasörüne indirilir. `make run` ilk çalıştırmada
256 MiB'lık bir FAT32 veri diski (`build/disk.img`) oluşturur; Larp onu
`/mnt/vda1` olarak bağlar.

Ayarlanabilir değişkenler:

| Değişken | Varsayılan | Açıklama |
|---|---|---|
| `MEMORY` | `512M` | Bellek |
| `CPUS` | `2` | İşlemci sayısı |
| `AUDIO` | `pa` (macOS'ta `coreaudio`) | QEMU ses arka ucu: `pa`, `alsa`, `coreaudio`, `dsound`, `none` |
| `HTTP_PORT` | `8080` | Konuktaki 80. port ana makinede bu porta yönlenir |
| `QEMUFLAGS` | | QEMU'ya eklenecek ek seçenekler |

Örneğin Larp'ta `httpd /home/larp &` çalıştırıp ana makinede tarayıcıyla
`http://localhost:8080/` adresini açabilirsiniz.

## İlk adımlar

Açılışta metin konsolunda `larp` kullanıcısıyla `lsh` kabuğu başlar. Varsayılan
parolalar `larp` (kullanıcı `larp`) ve `larp` (`root`); `passwd` ile
değiştirin.

```sh
help                        # komutlar
yardim ls                   # bir komutun kılavuzu
masa                        # konsoldan masaüstüne dön (Ctrl+Alt+Backspace ile çıkış)
larpfetch                   # sistem özeti
edit notlar.txt             # metin editörü
ping 10.0.2.2               # ağ (QEMU ağ geçidi)
fetch https://example.com/  # HTTPS ile indir
gez https://nodejs.org      # metin konsolunda web'de gez (h: yardım)
tarayici https://nodejs.org # masaüstünde grafik tarayıcı
play /usr/share/sounds/acilis.wav
keymap us                   # ABD klavye düzeni (varsayılan Türkçe Q)
shutdown                    # kapat
```

USB/ISO'dan ya da QEMU'da `make run` ile açılan canlı sistemde kök dosya
sistemi bellektedir: `/home/larp` altındaki değişiklikler yeniden başlatınca
kaybolur. Kalıcı dosyalar için bağlı bir diske (ör. `/mnt/vda1`, `/mnt/sda1`)
yazın ya da Larp'ı diske kurun. Kurulu sistemde kök ext2'dir ve `/home`
kalıcıdır. Ayrıntılar: `/home/larp/BENIOKU.txt`.

## Gerçek donanımda çalıştırma

1. `make release` ile `larp.iso` oluşturun.
2. ISO'yu bir USB belleğe **ham olarak** yazın:
   - Linux: `sudo dd if=larp.iso of=/dev/sdX bs=4M status=progress && sync`
   - Windows: Rufus (**DD modu**) ya da balenaEtcher
   - macOS: balenaEtcher
3. Bilgisayarın açılış menüsünden USB'yi seçin (çoğunlukla F12, F11, F8 ya da Esc).
   UEFI'de **Secure Boot kapalı** olmalıdır. Eski BIOS (CSM) ile de açılır.

USB bellekteki ISO yalnızca okunur. Dosya saklamak için FAT32 ya da ext2
biçimli ikinci bir USB bellek takın: `/mnt/` altına otomatik bağlanır.
Takılı disklerdeki FAT32 ve ext2 bölümleri de yazılabilir olarak bağlanır.

### Diske kurulum

```sh
bolum                 # diskleri listele
su -c 'kur sda'       # sda diskine kur
```

`kur` **diskteki her şeyi siler** ve onay için `evet` yazmanızı ister. Diskte
64 MiB EFI bölümü, 1 MiB BIOS önyükleme bölümü ve ext2 kök bölümü oluşturur;
en az 320 MiB gerekir. Hedef diskin bölümleri bağlıysa önce `umount` ile
ayırın. `bolum` ve `mkfs` de veri siler; dikkatli kullanın.

### Donanım desteği

| Bileşen | Desteklenen | Desteklenmeyen |
|---|---|---|
| İşlemci | x86_64, çok çekirdekli (SMP) | 32 bit |
| Ekran | UEFI GOP / VESA framebuffer, Limine menüsünden çözünürlük seçimi, yüksek çözünürlükte 2× ölçek | Ekran kartı hızlandırması, açıkken çözünürlük değiştirme |
| Klavye/fare | PS/2, USB HID (xHCI, EHCI, hub arkasında) | Yalnızca UHCI/OHCI'li çok eski USB denetleyicileri |
| Depolama | SATA (AHCI), NVMe, USB bellek, virtio | IDE modundaki SATA, RAID modu (Intel RST: BIOS'ta AHCI seçin) |
| Ağ | Intel e1000/e1000e, Realtek RTL8111/8168/8169/8136, virtio-net | Wi-Fi, Broadcom |
| Ses | Intel HD Audio (HDMI/DP dahil) | USB ses kartları |
| Dosya sistemi | ext2, FAT32 (okuma/yazma) | NTFS, ext4, exFAT |

Realtek RTL8168, Intel I219, HDA jak algılama ile HDMI, pil/kapak/gömülü
denetleyici desteği ve MWAIT derin uyku durumları gerçek donanımda denenmedi:
QEMU bu donanımları taklit etmiyor. Denerseniz `larp-rapor` komutunun çıktısı
sorun bildirmek için yardımcı olur.

### Bilinen eksikler

- Wi-Fi henüz yok (bkz. [PLAN.md](PLAN.md)).
- `tarayici` çerçeve (iframe), WebGL, WebAssembly,
  ses ve video desteklemez; büyük betikli sitelerin çoğu bu yüzden eksik görünür.
- Kriptografi ve TLS kodu bu projeye özeldir ve dışarıdan bir güvenlik
  denetiminden geçmemiştir; hassas veriler için güvenmeyin.

### Sorun giderme

- **Açılmıyor / siyah ekran:** Secure Boot'u kapatın; olmuyorsa CSM/eski
  BIOS kipini ya da Limine menüsünden başka bir çözünürlük deneyin. Limine
  menüsü görünüyorsa önyükleme çalışıyordur.
- **Klavye çalışmıyor:** BIOS'ta "USB legacy support"u açın ya da PS/2
  klavye deneyin. Tuşlar yanlışsa `keymap us` / `keymap tr`.
- **Disk görünmüyor:** BIOS'ta SATA kipini AHCI yapın. `lsblk` ve `lspci`
  ile algılanan aygıtlara bakın.
- **Ses yok:** `cat /proc/sound` ses kartının bulunup bulunmadığını gösterir.
  Bazı dizüstü bilgisayarlarda hoparlör, üreticiye özel ayar gerektirir;
  kulaklık çıkışını deneyin.
- **Hata ekranı (panik):** Ekrandaki mesaj ve yığın izi, sorunun kaynağını
  gösterir. Çekirdek günlüğü `dmesg` ile okunur ve seri porttan (COM1,
  115200 baud) da yazılır.

## Proje yapısı

```
Larp/
├── kernel/src/
│   ├── main.rs           açılış sırası
│   ├── arch/x86_64/      GDT, IDT, APIC, kesmeler, FPU
│   ├── mm/               fiziksel/sanal bellek, heap, takas
│   ├── task/             iş parçacıkları, zamanlayıcı
│   ├── proc.rs           süreçler, adres alanı
│   ├── syscall.rs        sistem çağrıları
│   ├── fs/               VFS, ramfs, ext2, FAT32, devfs, procfs, sayfa önbelleği
│   ├── block/            blok katmanı, önbellek, bölümler
│   ├── net/              ARP, IPv4, IPv6, ICMP, UDP, TCP, DHCP, DNS, soketler
│   ├── aml/              ACPI AML yorumlayıcısı
│   └── drivers/          konsol, PS/2, PCI, AHCI, NVMe, virtio, ağ kartları,
│                         USB, HDA ses, PTY, TTY
├── abi/                  çekirdek ↔ kullanıcı alanı ortak tanımları
├── userspace/
│   ├── liblarp/          kullanıcı programları için kütüphane
│   ├── gui/              grafik arayüz kütüphanesi
│   ├── libc/             C kütüphanesi
│   ├── ports/            Lua, TinyCC, DOOM
│   ├── c/                C ile yazılmış programlar
│   └── programs/src/bin/ programlar (lsh, edit, masa, ...)
├── base/                 kök dosya sistemine kopyalanan dosyalar
├── tools/                disk, ses ve resim üreticileri, C derleyici, testler
├── docs/                 mimari belgeler, ekran görüntüleri
├── limine.conf           önyükleme menüsü
└── Makefile
```

Mimari belgeler (İngilizce): [bellek](docs/memory.md),
[zamanlayıcı](docs/scheduler.md), [dosya sistemi](docs/vfs.md),
[ağ](docs/network.md), [JavaScript](docs/javascript.md).

## Üçüncü taraf parçalar

| Parça | Nerede | Lisans |
|---|---|---|
| [Limine](https://github.com/limine-bootloader/limine) önyükleyicisi | derlemede indirilir, ISO'ya ve `kur` için initrd'ye kopyalanır | kendi deposundaki `LICENSE` |
| Lua 5.4.7 | [`userspace/ports/lua`](userspace/ports/lua/LARP.md) | MIT ([`LICENSE`](userspace/ports/lua/LICENSE)) |
| TinyCC 0.9.28rc | [`userspace/ports/tcc`](userspace/ports/tcc/LARP.md) | GNU LGPL 2.1 ([`COPYING`](userspace/ports/tcc/COPYING)) |
| Crispy Doom 7.2.0 | [`userspace/ports/doom`](userspace/ports/doom/LARP.md) | GNU GPL 2+ ([`COPYING.md`](userspace/ports/doom/COPYING.md)) |
| [Freedoom](https://freedoom.github.io) 0.13.0 oyun içeriği | derlemede indirilir, initrd'ye kopyalanır | BSD-3-Clause |
| Instrument Sans yazı tipi | `base/usr/share/fonts` | SIL OFL 1.1 ([`OFL.txt`](base/usr/share/fonts/OFL.txt)) |
| Liberation yazı tipleri | `base/usr/share/fonts` | SIL OFL 1.1 ([`LICENSE-Liberation.txt`](base/usr/share/fonts/LICENSE-Liberation.txt)) |
| DejaVu Sans yazı tipi | `base/usr/share/fonts` | Bitstream Vera ([`LICENSE-DejaVu.txt`](base/usr/share/fonts/LICENSE-DejaVu.txt)) |
| Adobe Glyph List | `userspace/gui/src/pdf/glifler.txt` | BSD-3-Clause ([`LICENSE-AGL.txt`](base/usr/share/fonts/LICENSE-AGL.txt)) |
| Mozilla kök sertifikaları | [`base/etc/ssl/certs.pem`](base/etc/ssl/certs.pem) | MPL 2.0 |

Ayrıca derleme sırasında birkaç Rust crate'i (`limine`, `spin`, `log`,
`x86_64`, `noto-sans-mono-bitmap`, `libm`) indirilir.

## Lisans

Larp [MIT lisansıyla](LICENSE) dağıtılır. Yukarıdaki üçüncü taraf parçalar kendi
lisanslarında kalır.
