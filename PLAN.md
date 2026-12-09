# Larp — Geliştirme Planı

Larp, x86_64 PC'ler için Rust ile sıfırdan yazılan bir işletim sistemi.
Hedefimiz bir oyuncak değil: gerçek donanımda açılan, çoklu görev yapan, kendi
dosya sistemi, sürücüleri, kabuğu ve grafik arayüzü olan, düzgün tasarlanmış bir OS.
Hız değil sağlamlık önceliklidir; her aşama bitmeden bir sonrakine geçilmez.

## Temel kararlar

| Konu | Karar | Neden |
|---|---|---|
| Mimari | x86_64 | Hedef: normal PC'ler |
| Önyükleme | [Limine](https://github.com/limine-bootloader/limine) (v11) | UEFI + BIOS, hazır framebuffer, bellek haritası, higher-half |
| Dil | Rust nightly, `#![no_std]`, hedef `x86_64-unknown-none` | `x86-interrupt` ABI vb. için nightly gerekir |
| Kernel tipi | Monolitik, modüler iç yapı | Daha basit ve hızlı; sürücüler net arayüzlerle ayrılır |
| Adres düzeni | Higher-half kernel (`0xffffffff80000000`), HHDM üzerinden fiziksel bellek | Limine standardı |
| Test | QEMU (OVMF/UEFI + SeaBIOS), seri port logu, otomatik testler | Telefondan geliştirme için ekran görüntüsü + log |
| Kullanıcı alanı | Ring 3, `syscall`/`sysret`, ELF programlar | Gerçek süreç izolasyonu |
| API tarzı | POSIX benzeri (open/read/write/fork-exec yerine spawn) | Tanıdık, port etmesi kolay |

## Dizin yapısı

```
Larp/
├── kernel/            # Kernel crate'i
│   ├── src/
│   │   ├── main.rs        # Giriş noktası (kmain)
│   │   ├── boot.rs        # Limine istekleri
│   │   ├── arch/x86_64/   # GDT, IDT, APIC, port I/O ...
│   │   ├── drivers/       # Seri port, framebuffer, klavye, disk ...
│   │   ├── mm/            # Fiziksel/sanal bellek, heap
│   │   ├── task/          # Süreçler, zamanlayıcı
│   │   ├── fs/            # VFS, dosya sistemleri
│   │   └── ...
│   └── linker.ld
├── userspace/         # liblarp kütüphanesi + programlar (lsh, edit, masa...)
├── limine.conf        # Bootloader menüsü
├── Makefile           # build / iso / run
└── PLAN.md
```

## Yol haritası

Her aşamanın sonunda: QEMU'da çalışır, log temiz, gerekiyorsa test eklendi.

> Not: APIC gibi MMIO aygıtları kendi sayfa tablolarımızı gerektirdiği için Aşama 5 (bellek), Aşama 4'ten önce uygulanır.

### Aşama 0 — Altyapı ✅
- [x] Nightly toolchain sabitleme (`rust-toolchain.toml`)
- [x] Cargo workspace, `x86_64-unknown-none` hedefi
- [x] Linker script (higher-half, Limine request bölümleri)
- [x] Makefile: `kernel`, `iso`, `run` (UEFI), `run-bios`, `run-headless`
- [x] Limine'nin otomatik indirilmesi

### Aşama 1 — İlk açılış ✅
- [x] Limine istekleri: base revision, framebuffer, bellek haritası, HHDM, bootloader bilgisi, firmware tipi
- [x] COM1 seri port sürücüsü (16550 UART)
- [x] `log` crate'i ile seviyeli loglama (seri + ekran)
- [x] Panic ekranı (seri + kırmızı ekran)
- [x] `hlt` döngüsü

### Aşama 2 — Ekran konsolu ✅
- [x] Framebuffer sürücüsü (piksel formatından bağımsız renk dönüşümü)
- [x] Anti-aliased Noto Sans Mono font, Türkçe karakter desteği (ç ğ ı İ ö ş ü)
- [x] Kaydırma, renkler, `print!` / `println!`
- [x] Açılış ekranı: logo + sistem bilgisi
- [x] Heap gelince: gölge tampon ile hızlı kaydırma (Aşama 5'te yapıldı)

### Aşama 3 — CPU temelleri ✅
- [x] GDT + TSS (çift hata, NMI, makine denetimi için ayrı IST yığınları)
- [x] IDT: 256 vektör için assembly giriş stub'ları, ortak `TrapFrame`
- [x] Ayrıntılı hata ekranı: register dökümü, CR0-CR4
- [x] Page fault ayrıntıları (CR2, hata kodu çözümleme)
- [x] Stack trace (frame pointer) + kernel ELF sembol tablosundan isim çözümleme
- [x] CPU özellikleri (CPUID), NX / WP / SMEP / UMIP etkinleştirme

### Aşama 4 — Kesmeler ve zaman ✅
- [x] Eski 8259 PIC'i kapatma
- [x] ACPI tablolarını okuma (RSDP → XSDT/RSDT → MADT, HPET, FADT, MCFG, DSDT'den `\_S5`)
- [x] Local APIC (xAPIC/x2APIC) + I/O APIC, ISA kesme geçersiz kılmaları
- [x] APIC timer (HPET/PIT ile kalibrasyon), TSC tabanlı monoton saat
- [x] CMOS RTC (tarih/saat, BCD/12 saat desteği)
- [x] PS/2 klavye sürücüsü (Türkçe Q ve ABD düzenleri, AltGr, Caps/Num Lock LED'leri)
- [x] PS/2 fare (IntelliMouse tekerleği)

### Aşama 5 — Bellek yönetimi ✅
- [x] Fiziksel sayfa ayırıcı: buddy allocator (4 KiB – 8 MiB bloklar, kardeş birleştirme)
- [x] Kendi sayfa tablolarımız: HHDM (2 MiB sayfalar), kernel bölümleri W^X izinleriyle
- [x] PAT: framebuffer için write-combining, MMIO için önbelleksiz eşleme
- [x] Kernel heap + `alloc` (`Box`, `Vec`, `String`, `BTreeMap`)
- [x] Slab allocator (8 boyut sınıfı, 16 B – 2 KiB)
- [x] Koruma sayfalı kernel yığınları
- [x] Bootloader-reclaimable belleği geri kazanma
- [x] Konsol için RAM'de gölge tampon (hızlı kaydırma)

### Aşama 6 — Çoklu görev ✅
- [x] Kernel thread'leri, context switch (assembly), koruma sayfalı yığınlar
- [x] Preemptive round-robin zamanlayıcı (APIC timer, 20 ms dilim, kesilebilir kernel)
- [x] Uyku, zaman aşımlı bekleme kuyrukları, bloklayan mutex, kesme-güvenli spinlock
- [x] SMP: diğer CPU çekirdeklerini başlatma, GS tabanlı per-CPU veriler, idle görevleri, IPI'ler
- [x] Tek kilitli global çalışma kuyruğu (kayıp uyandırma ve çift çalışmaya karşı güvenli)

### Aşama 7 — Kullanıcı alanı ✅
- [x] Süreç yapısı: ayrı adres alanı, PID, dosya tanımlayıcı tablosu, talep üzerine sayfalama
- [x] Ring 3'e geçiş, `syscall` girişi (dönüş `iretq` ile; kesilebilir bekleme + Ctrl+C ile sonlandırma)
- [x] ~40 sistem çağrısı: `exit`, `write`, `read`, `open`, `close`, `spawn`, `wait`, `mmap`, `pipe`, `poll`, `ioctl`, `readdir`, ...
- [x] ELF64 yükleyici (W^X segmentler)
- [x] `liblarp`: kullanıcı programları için Rust kütüphanesi (ayırıcı, G/Ç, dosya, süreç, zaman, terminal)
- [x] İlk kullanıcı programları: `init`, `minish`, `systest` (26 test), `hello`
- [x] TTY satır disiplini (kanonik/ham mod), ACPI kapatma/yeniden başlatma

### Aşama 8 — Dosya sistemleri ✅
- [x] VFS katmanı (inode, mount noktaları, yol çözümleme)
- [x] initramfs (Limine modülü olarak tar arşivi)
- [x] devfs (`/dev/tty`, `/dev/null`, `/dev/zero`, `/dev/random`), procfs, tmpfs
- [x] Blok cihaz katmanı + 4 KiB geri-yazmalı LRU önbellek (bdflush görevi), MBR/GPT bölümleri
- [x] FAT32 (okuma + yazma, uzun dosya adları, dizinler, taşıma, küçültme), otomatik bağlama (`/mnt/<disk>`)
- [x] Test için sürücüler: PCI/PCIe tarama, AHCI, virtio-blk (MSI/MSI-X)
- [ ] (İleride) ext2 veya kendi dosya sistemimiz

### Aşama 9 — Sürücüler ✅
- [x] PCI/PCIe tarama (ECAM, köprüleri izleyerek), MSI/MSI-X
- [x] AHCI (SATA diskler)
- [x] NVMe (yönetici + G/Ç kuyruğu, PRP listeleri)
- [x] virtio-blk, virtio-net (modern PCI taşıması), e1000/e1000e ağ kartları
- [x] USB: xHCI + HID (klavye/fare, yazılımla tuş tekrarı) + yığın depolama (BOT/SCSI, sıcak takma ile otomatik bağlama)

### Aşama 10 — Kabuk ve araçlar ✅
- [x] Konsol VT100/xterm alt kümesi: imleç, satır/karakter düzenleme, kaydırma bölgesi, alternatif ekran, 256 renk
- [x] `lsh` (Larp shell): satır düzenleme, geçmiş, sekme tamamlama, pipe, yönlendirme, `&&`/`||`, arka plan işleri, değişkenler, joker karakterler, takma adlar, betikler
- [x] Temel araçlar: `ls`, `cat`, `echo`, `mkdir`, `rm`, `cp`, `mv`, `touch`, `stat`, `ps`, `kill`, `free`, `uptime`, `clear`, `df`, `mount`, `umount`, `sync`, `shutdown`, `reboot`, `date`, `uname`, `sleep`, `head`, `tail`, `wc`, `grep` (düzenli ifade), `sort`, `uniq`, `tee`, `seq`, `yes`, `find`, `du`, `tree`, `hexdump`, `which`, `test`, `lsblk`, `lspci`, `dmesg`, `keymap`, `calc`, `larpfetch`
- [x] Tam ekran uygulamalar: `edit` (metin editörü: renklendirme, arama/değiştirme, geri alma), `less`, `top`

### Aşama 11 — Grafik arayüz ✅
- [x] Çekirdek: sözde terminaller (PTY, `openpty`), `/dev/input` (klavye/fare devralma), framebuffer'ın kullanıcı alanına eşlenmesi; grafik arayüz açıkken metin konsolu gölge tampona çizilir
- [x] `masa` masaüstü: hasar takipli birleştirici (compositor), duvar kâğıdı, üst panel (başlat menüsü, görev düğmeleri, saat, işlemci/bellek), masaüstü simgeleri
- [x] Pencereler: gölge, yuvarlak köşeler, sürükleme, kenar/köşeden boyutlandırma, büyütme/küçültme/kapatma, odak, Alt+Tab, Alt+F4, Ctrl+Alt+T
- [x] Çizim katmanı: kenar yumuşatmalı şekiller, ikonlar, Noto Sans Mono yazı tipi (16/24 px)
- [x] Uygulamalar: Terminal (VT100 öykünücüsü, geri kaydırma), Dosyalar, Sistem İzleyici (grafikler, süreç sonlandırma), Hesap Makinesi, Larp Hakkında

### Aşama 12 — Ağ, ses ve son dokunuşlar ✅
- [x] Ağ yığını: Ethernet, ARP (önbellek + bekleyen paket kuyruğu), IPv4, ICMP (yankı), UDP, TCP (tam durum makinesi, yeniden gönderim, hızlı yeniden gönderim, pencere yönetimi, TIME_WAIT), yerel döngü (127.0.0.1)
- [x] DHCP istemcisi (açılışta otomatik adres), DNS çözücü (önbellekli)
- [x] Soket sistem çağrıları (`socket`, `bind`, `connect`, `listen`, `accept`, `sendto`, `recvfrom`, `shutdown`), `poll` ile birlikte kullanılabilir; `/proc/net`
- [x] Araçlar: `ifconfig`, `ping`, `host`, `fetch` (HTTP indirici), `nc` (netcat), `httpd` (dosya sunucusu, dizin listeleme), `netstat`
- [x] Ses: Intel HDA sürücüsü (CORB/RIRB, codec keşfi ve çıkış yolu kurma, 48 kHz 16 bit stereo DMA akışı, çok süreçli karıştırma), `/dev/dsp`; `play` (WAV, her örnekleme hızı), `beep`, `volume`; masaüstünde açılış/kapanış sesi ve ses düzeyi simgesi
- [x] Güç yönetimi (ACPI kapatma/yeniden başlatma)
- [x] Gerçek donanım notları ve donanım destek tablosu (README), sürüm 1.0.0, optimize derlemenin 4 çekirdek / 2 GiB / USB / ağ / ses ile sınanması
- [x] Son cilalar: `larpfetch` ve "Larp Hakkında"da ağ/ses bilgisi, `calc`'ta trigonometri, `make run`'da ağ ve ses aygıtları

**Tüm aşamalar tamamlandı — Larp 1.0.** 🎉

### İleride yapılabilecekler
- ext2 ya da kendi kalıcı kök dosya sistemimiz (şu an kök ramfs, kalıcı veri FAT32'de)
- Daha fazla ağ kartı (Realtek RTL8111/8168, Intel I219), IPv6, TLS (https)
- USB EHCI/OHCI, USB ses, HDMI ses
- Ekran kartı sürücüleri (çözünürlük değiştirme, hızlandırma)
- Daha çok uygulama: resim görüntüleyici, metin editörünün grafik sürümü, basit bir web tarayıcısı

## Geliştirme

```sh
make run          # UEFI ile QEMU'da çalıştır (pencere)
make run-bios     # BIOS ile QEMU'da çalıştır
make run-headless # Pencere yok, seri çıktı terminalde
make iso          # larp.iso üret
```

Gerçek PC'de denemek için `larp.iso` dosyasını USB'ye yaz (ör. `dd` veya Rufus/balenaEtcher, DD modu).
