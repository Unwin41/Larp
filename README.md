# Larp

x86_64 PC'ler için Rust ile sıfırdan yazılmış bir işletim sistemi. Kendi
çekirdeği, sürücüleri, dosya sistemleri, TCP/IP yığını, ses sürücüsü, kabuğu,
metin editörü ve pencereli bir grafik masaüstü vardır. Hiçbir hazır OS
bileşeni kullanılmaz; önyükleyici (Limine) dışındaki her şey bu depodadır.

![Larp masaüstü](docs/screenshots/desktop-network.png)

| | |
|---|---|
| ![Dosya yöneticisi](docs/screenshots/desktop.png) | ![Uygulamalar](docs/screenshots/desktop-apps.png) |
| ![Kabuk](docs/screenshots/shell.png) | ![Editör](docs/screenshots/editor.png) |
| ![Grafik tarayıcı](docs/screenshots/browser-graphical.png) | ![Metin tarayıcısı](docs/screenshots/browser.png) |

**Sürüm 1.0** · çekirdek ~34 000 satır, kullanıcı alanı ~72 000 satır Rust ·
68 program · [ayrıntılı geliştirme planı](PLAN.md)

## Özellikler

**Çekirdek**
- UEFI ve BIOS'tan açılış (Limine), higher-half çekirdek, W^X, NX/SMEP/UMIP
- Buddy + slab ayırıcılar, kendi sayfa tabloları, talep üzerine sayfalama, PAT (write-combining framebuffer)
- SMP: tüm çekirdekler, kesilebilir çekirdek, preemptive zamanlayıcı, IPI'ler
- ACPI (MADT, HPET, MCFG, FADT, `\_S5` ile kapatma), Local/I/O APIC, HPET/TSC saat, RTC
- Ring 3 süreçler, 49 sistem çağrısı, ELF yükleyici, borular, `poll`, sözde terminaller (PTY)
- Panik ekranı: yazmaç dökümü, sembollü yığın izi

**Dosya sistemleri ve depolama**
- VFS; ramfs (kök), initramfs (tar), devfs, procfs (`/proc/net`, `/proc/sound`, `/proc/tasks`...)
- FAT32 okuma/yazma (uzun adlar, Türkçe karakterler), MBR/GPT bölümleri, otomatik bağlama (`/mnt/<disk>`)
- 4 KiB geri-yazmalı blok önbelleği
- AHCI (SATA), NVMe, virtio-blk, USB yığın depolama (sıcak takma)

**Ağ**
- Sürücüler: Intel e1000/e1000e (8254x, 82574, I217/82579), virtio-net
- Ethernet, ARP, IPv4, ICMP, UDP, TCP (yeniden/hızlı yeniden gönderim, pencere yönetimi), yerel döngü
- DHCP ile otomatik ya da elle adres (`/etc/ag`), önbellekli DNS çözücü, açılışta NTP ile saat eşitleme
- TLS 1.3 ve 1.2 istemcisi (X25519/P-256, ChaCha20-Poly1305, AES-GCM, ECDSA/RSA sertifika zinciri, OCSP zımbalama, oturum sürdürme, Mozilla kökleri)
- `gez`: metin tabanlı web tarayıcısı (HTTPS, tablolar, formlar, çerezler, yer imleri, terminalde resimler)
- `tarayici`: masaüstü için grafik web tarayıcısı; kendi CSS ve yerleşim motoru (flex, grid, tablo, yüzen kutular, medya sorguları, değişkenler), gerçek yazı tipleri, PNG/JPEG/GIF/SVG resimler, sekmeler, formlar, yer imleri, geçmiş, indirme, sayfada arama, yakınlaştırma (JavaScript yok)
- Araçlar: `ifconfig`, `ping`, `host`, `fetch` (HTTP ve HTTPS), `nc`, `httpd` (web sunucusu), `netstat`, `ntp`

**Ses**
- Intel HD Audio: codec keşfi, çıkış yolu kurma, 48 kHz/16 bit stereo DMA, çok programlı karıştırma
- `play` (WAV; her örnekleme hızı ve bit derinliği), `beep`, `volume`; masaüstünde açılış sesi ve ses simgesi

**Giriş**
- PS/2 klavye ve fare (tekerlek), USB xHCI + HID klavye/fare
- Türkçe Q ve ABD klavye düzenleri (`keymap tr` / `keymap us`)

**Kullanıcı alanı**
- `lsh` kabuğu: satır düzenleme, geçmiş, Tab tamamlama, `|`, `>`, `>>`, `<`, `2>&1`, `&&`, `||`, `&` arka plan işleri, değişkenler, joker karakterler
- Betik dili: `if`/`elif`/`else`, `while`/`until`, `for`, `case`, işlevler (`local`, `return`), `$(...)`, `$((...))`, `read`, `test`/`[`
- `edit` (sözdizimi renklendirme, arama/değiştirme, geri alma), `less`, `top`
- 60'tan fazla araç: `ls`, `cat`, `cp`, `mv`, `rm`, `grep` (düzenli ifade), `find`, `sort`, `ps`, `kill`, `df`, `mount`, `lspci`, `lsblk`, `dmesg`, `calc`, `larpfetch`...
- `yardim`: her komut için Türkçe kılavuz sayfaları (`yardim tar`, `yardim -k disk`)
- `liblarp`: programlar için Rust standart kütüphanesi (dosya, süreç, terminal, ağ, ses, matematik)

**Grafik masaüstü (`masa`)**
- Hasar takipli birleştirici, kenar yumuşatmalı çizim, gölgeli ve yuvarlak köşeli pencereler
- Sürükleme, boyutlandırma, büyütme/küçültme, Alt+Tab, Alt+F4, Ctrl+Alt+T, başlat menüsü, görev çubuğu
- Uygulamalar ayrı süreçtir ve masaüstüyle paylaşılan bellek + yerel soket üzerinden konuşur; biri çökerse masaüstü ayakta kalır
- Terminal (VT100), Dosyalar, Tarayıcı, Not Defteri, Resim, Müzik (WAV, FLAC), Saat, Oyunlar, Ekran Görüntüsü, Ayarlar, Sistem İzleyici, Hesap Makinesi
- Dört sanal masaüstü, pencere yaslama, kilit ekranı, pano, sürükle-bırak, bildirimler (`bildir`)
- `gui` kütüphanesi: çizim, TrueType yazı, resim çözücüler (PNG, JPEG, GIF, SVG, BMP) ve bileşenler

## Derleme ve çalıştırma

Gerekenler: `rustup`, `make`, `git`, `xorriso`, `python3`, bir C derleyicisi,
`qemu-system-x86_64` ve UEFI için OVMF.

```sh
# Ubuntu / Debian
sudo apt install make git xorriso mtools gcc clang lld llvm python3 python3-pil qemu-system-x86 ovmf

make run          # QEMU'da UEFI ile çalıştır (pencere, ses, ağ)
make run-bios     # BIOS ile çalıştır
make run-headless # pencere yok, seri çıktı terminalde
make release      # optimize derleme (gerçek donanım için önerilir)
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

Örneğin Larp'ta `httpd &` çalıştırıp ana makinede tarayıcıyla
`http://localhost:8080/` adresini açabilirsiniz.

## İlk adımlar

Açılışta metin konsolunda `lsh` kabuğu başlar:

```sh
help                        # komutlar
masa                        # grafik masaüstü (Ctrl+Alt+Backspace ile çıkış)
larpfetch                   # sistem özeti
edit notlar.txt             # metin editörü
ping 10.0.2.2               # ağ
fetch http://example.com/   # HTTP ile indir
gez https://nodejs.org      # metin konsolunda web'de gez (h: yardım)
tarayici https://nodejs.org # masaüstünde grafik tarayıcı
play /usr/share/sounds/acilis.wav
keymap us                   # ABD klavye düzeni (varsayılan Türkçe Q)
shutdown                    # kapat
```

`/home/larp` bellekte tutulur; kalıcı dosyalar için bağlı bir FAT32 diskine
(ör. `/mnt/vda1`, `/mnt/sda1`) yazın. Ayrıntılar: `/home/larp/BENIOKU.txt`.

## Gerçek donanımda çalıştırma

1. `make release` ile `larp.iso` oluşturun.
2. ISO'yu bir USB belleğe **ham olarak** yazın:
   - Linux: `sudo dd if=larp.iso of=/dev/sdX bs=4M status=progress && sync`
   - Windows: Rufus (**DD modu**) ya da balenaEtcher
   - macOS: balenaEtcher
3. Bilgisayarın açılış menüsünden USB'yi seçin (çoğunlukla F12, F11, F8 ya da Esc).
   UEFI'de **Secure Boot kapalı** olmalıdır. Eski BIOS (CSM) ile de açılır.

USB bellekteki ISO yalnızca okunur. Dosya saklamak için FAT32 biçimli ikinci
bir USB bellek takın: `/mnt/sdb1` gibi bir yere otomatik bağlanır. Larp
mevcut diskleri biçimlendirmez ve yalnızca FAT32 bölümlerine yazar.

### Donanım desteği

| Bileşen | Desteklenen | Desteklenmeyen |
|---|---|---|
| İşlemci | x86_64, çok çekirdekli (SMP) | 32 bit |
| Ekran | UEFI GOP / VESA framebuffer (her çözünürlük) | Ekran kartı hızlandırması, çözünürlük değiştirme |
| Klavye/fare | PS/2, USB (xHCI üzerinden HID) | Yalnızca EHCI/OHCI'li çok eski USB denetleyicileri |
| Depolama | SATA (AHCI), NVMe, USB bellek, virtio | IDE modundaki SATA, RAID modu (Intel RST: BIOS'ta AHCI seçin) |
| Ağ | Intel e1000/e1000e kablolu kartlar, virtio-net | Wi-Fi, Realtek ve Broadcom kartlar |
| Ses | Intel HD Audio (çoğu masaüstü ve dizüstü) | USB ses kartları, HDMI ses |
| Dosya sistemi | FAT32 (okuma/yazma) | NTFS, ext4, exFAT |

### Sorun giderme

- **Açılmıyor / siyah ekran:** Secure Boot'u kapatın; olmuyorsa CSM/eski
  BIOS kipini deneyin. Limine menüsü görünüyorsa önyükleme çalışıyordur.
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
│   ├── arch/x86_64/      GDT, IDT, APIC, kesmeler, bağlam değiştirme
│   ├── mm/               fiziksel/sanal bellek, heap
│   ├── task/             iş parçacıkları, zamanlayıcı, bekleme kuyrukları
│   ├── proc.rs           süreçler, ELF yükleme
│   ├── syscall.rs        sistem çağrıları
│   ├── fs/               VFS, ramfs, FAT32, devfs, procfs, borular
│   ├── block/            blok katmanı, önbellek, bölümler
│   ├── net/              ARP, IPv4, ICMP, UDP, TCP, DHCP, DNS, soketler
│   └── drivers/          konsol, PS/2, PCI, AHCI, NVMe, virtio, e1000,
│                         USB (xHCI, HID, depolama), HDA ses, PTY, TTY
├── abi/                  çekirdek ↔ kullanıcı alanı ortak tanımları
├── userspace/
│   ├── liblarp/          kullanıcı programları için kütüphane
│   └── programs/src/bin/ programlar (lsh, edit, masa, ...)
├── base/                 kök dosya sistemine kopyalanan dosyalar
├── tools/                disk ve ses dosyası üreticileri
├── limine.conf           önyükleme menüsü
└── Makefile
```
