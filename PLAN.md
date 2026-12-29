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
- [x] (İleride) ext2 veya kendi dosya sistemimiz — ext2 Aşama 17'de yapıldı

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

## Larp 2.0 yol haritası

Boyut: **S** birkaç saat · **M** bir gün · **L** birkaç gün · **XL** bir hafta ve üstü.
Önerilen sıra: 13 → 14 → 15 → 16 → 17 → 18 → 19 → 20. Her aşamanın sonunda yine
QEMU testi, PLAN güncellemesi, commit ve push.

### Aşama 13 — Sağlamlık ve otomatik testler ✅
Amaç: her değişiklikte "bir şey bozuldu mu?" sorusunu makine yanıtlasın.
- [x] `make test` (`tools/test.py`): QEMU'yu başsız açar, seri port üzerinden 14 senaryo koşar (açılış, `systest`, `fstest` ramfs/FAT32, kabuk, calc, ağ, TCP döngü, ana makineden HTTP, ses, stres, masaüstü ekran görüntüsü, kapanış, ses kaydında 1000 Hz bip çözümlemesi). `--smp`, `--bios`, `--only`, `--keep` seçenekleri.
- [x] GitHub Actions (`.github/workflows/ci.yml`): her push'ta birim testleri + ISO + `make test` (2 ve 4 çekirdek), ISO ve test çıktıları yapıt olarak; `v*` etiketinde optimize ISO GitHub sürümüne eklenir.
- [x] Birim testleri (`make unit`, `tools/hosttest`, 32 test): IP parça birleştirme, DNS ileti çözme (CNAME/AAAA, sıkıştırma döngüsü), sağlama toplamı, FAT 8.3/LFN adları, yol normalleştirme, sayfalı dosya deposu, liblarp `math` ve `regex`. Bunun için saf modüller ayrıldı (`net/frag`, `net/dnswire`, `net/checksum`, `fs/fatname`, `fs/path`, `fs/paged`). TCP durum makinesi QEMU içinde (tcp-döngü, stres, 20 MB aktarımlar) sınanıyor.
- [x] `stress [-r TUR] [-t testler] [-v]`: 200 süreç fırtınası, boru, 4×16 MiB bellek, 4 MiB TCP ve 200 UDP datagramı; sonunda boş bellek karşılaştırması. 4 çekirdekte sorunsuz. Bulunan hatalar: (1) çıkan sürecin sayfa tablosu, görev kesilip yeniden seçildiğinde kullanılmaya devam ediyordu → üçlü hata (cr3 artık atomik, serbest bırakmadan önce sıfırlanıyor); (2) `exit` sistem çağrısı süreç referansını geri dönmeyen bir çerçevede tutuyordu → her süreçte 64 KiB çekirdek yığını sızıyordu.
- [x] TCP: sıra dışı bölüm kuyruğu, gecikmeli ACK (2 bölüm / 40 ms), Nagle, NewReno (yavaş başlangıç, tıkanıklıktan kaçınma, hızlı yeniden gönderim/kurtarma, kısmi ACK), RFC 6298 RTT/RTO (Karn kuralı). QEMU'da ölçülen hız: indirme 11 → 16,5 MB/s, gönderme 4 → 14,8 MB/s.
- [x] IP parça birleştirme (16 paket, 15 sn zaman aşımı) ve büyük yüklerin parçalanarak gönderilmesi (`ping -s 4000`); ICMP "ulaşılamaz" gönderme (kapalı UDP portu, hız sınırlı) ve alma (bağlanan TCP ve UDP soketlerine hata olarak); DNS'te CNAME zinciri izleme, AAAA kaydı çözme (IPv6 Aşama 20'de).
- [x] Ek: ramfs dosyaları sayfalı depoya geçti (8 MB üstü dosyalarda "yazma hatası" giderildi, seyrek dosyalar yer kaplamıyor).

### Aşama 14 — Gerçek donanım uyumluluğu ✅
Amaç: sıradan bir masaüstü/dizüstü bilgisayarda klavye, disk, ağ ve ses çalışsın.
- [x] **USB hub desteği**: USB 2.0 hub sürücüsü, iç içe hub'lar, rota dizgesi ve
  TT (yüksek hızlı hub arkasında düşük/tam hızlı aygıtlar), çıkarma; testte
  klavye ve fare bir hub arkasında
- [x] `larp-rapor`: /proc'taki PCI, USB, disk, ses, codec, ACPI, AML, pil,
  kesme ve günlük bilgilerini USB belleğe (yoksa /tmp) yazar
- [x] Realtek RTL8111/8168/8169/8136 sürücüsü (C+ tanımlayıcıları, MSI)
- [x] Intel I217/I218/I219 (PCH) desteği e1000 sürücüsünde (LANPHYPC uyandırma)
- [x] HDA: jak algılama (kulaklık takılınca hoparlör susar), HDMI/DP ses
  çıkışları, /proc/codec dökümü
- [x] EHCI (USB 2.0) denetleyicisi; xHCI ile ortak `usb::Host` arayüzü. Intel
  yonga setlerinde portlar açılışta xHCI'ye alınır
- [x] Ekran: Limine menüsünden çözünürlük seçimi; 2560×1440 ve üzerinde
  konsolda büyük yazı tipi ve masaüstünde 2× ölçek (`/etc/ekran`: `olcek=1|2`)
- [x] ACPI AML yorumlayıcısı (`kernel/src/aml`): tüm veri/ifade işlem kodları,
  metotlar, Field/IndexField/BankField, SystemMemory/IO/PCI/EC/CMOS bölgeleri,
  `_OSI`, `_INI`/`_STA`/`_REG`, Load/LoadTable. Üzerine `acpi_rt`: SCI kesmesi,
  GPE'ler, gömülü denetleyici (EC) sorguları (`_Qxx`), Notify; güç düğmesi
  sistemi düzgünce kapatır, `\_PTS(5)` ve AML'den `\_S5`; kapak ve AC olayları;
  `/proc/pil` (pil yüzdesi, durum, kalan süre), panelde pil göstergesi,
  `/proc/aml` ad alanı dökümü. Ana makinede 13 test (iasl ile derlenmiş
  dizüstü taklidi tablo + QEMU q35 DSDT)

Not: RTL8168, I219, HDA jak/HDMI, pil/kapak/EC yalnızca derlenip birim
testlerle denendi; QEMU'da bu donanımlar yok. Gerçek makinede deneyen olursa
`larp-rapor` çıktısı çok işe yarar.

### Aşama 15 — İşlemci gücünü kullanmak ✅
- [x] Kullanıcı alanında FPU/SSE/AVX: iş parçacığı başına XSAVE/FXSAVE alanı, bağlam değişiminde kaydet/yükle; kullanıcı hedefinde `soft-float` kaldırıldı — **M**
- [x] Kullanıcı iş parçacıkları — **L**
  - Sistem çağrıları: `THREAD_SPAWN`, `THREAD_EXIT`, `FUTEX_WAIT`/`FUTEX_WAKE`, `GETTID`.
  - liblarp: `thread::spawn`/`Builder`/`JoinHandle` (join, ayrık iş parçacıkları), `sync::Mutex`, `Condvar`, `Once`. Standart çıktı tamponu ve bellek ayırıcı iş parçacıklarına uygun hale geldi.
  - Süreç çıkarken diğer iş parçacıkları durdurulup beklenir; iş parçacığı bitince yığını bırakılır, bekleyen `join` uyandırılır.
  - Çok iş parçacıklı süreçlerde `munmap` sonrası diğer işlemcilere TLB temizliği (IPI ile, onay beklenerek).
- [x] CPU başına çalışma kuyrukları, öncelikler, yük dengeleme — **L**
  - Her işlemcinin 5 öncelik bantlı kendi kuyruğu (nice -20..19); bant başına zaman dilimi.
  - Açlığı önleme: üst bant art arda 6 kez seçilince alt bantlar sırayla bir pay alır.
  - Uyanan görev önbelleği sıcak olan işlemciye gider; o belirgin biçimde yüklüyse en az yüklü işlemciye.
  - Boştaki işlemci başka kuyruktan en acil görevi çalar; düzenli dengeleme hem sayıya hem önceliğe bakar.
  - `SET_PRIORITY`/`GET_PRIORITY` sistem çağrıları, `nice` ve `renice` komutları, `/proc/zamanlayici`, `/proc/tasks`'ta NICE sütunu.
- [x] Bekleme sırasında `mwait` — **S**
  - MONITOR/MWAIT varsa boşta bekleme onunla yapılır (`sti; mwait`).
  - 100 ms'den uzun boşlukta daha derin C-state ipucu kullanılır; yalnızca APIC zamanlayıcısı derin uykuda da sayıyorsa (ARAT).
- [x] Testler: `stress -t thread` (mutex, condvar, join, ayrık, iş parçacıkları dönerken süreç çıkışı), `stress -t oncelik` (yüksek/düşük öncelik oranı > 4, 1/2/4 işlemcide ~20), `stress -t fpu`.
- [x] Hata ayıklama: Ctrl+\ çekirdek görev dökümünü seri porta yazar (test zaman aşımında otomatik basılır). Kilit (`IrqMutex`) tutarken uyuyan kod yığın iziyle raporlanır; `çekirdek-günlüğü` testi bunu denetler.
- Bulunan ve düzeltilen hatalar:
  - `fs::sync_all`, kancaları `IrqMutex` tutarken çağırıyordu. USB diske `sync` sırasında görev başka işlemcide uyanınca işlemci başına kesinti sayacı bozuluyor, iki işlemcide de kesinti (preemption) kalıcı olarak kapanıyordu.
  - Yeni iş parçacığının kullanıcı moduna giriş çerçevesi kesmeler açıkken o anki yığının üstüne yazılıyordu; araya giren bir kesme çerçeveyi bozabiliyordu.
- Gerçek donanımda denenmedi: MWAIT derin uyku ipuçları (QEMU'da yalnızca C1).

### Aşama 16 — Süreç modeli ve POSIX uyumu
- [x] Sinyaller: SIGINT, SIGTERM, SIGCHLD, SIGSEGV, kullanıcı işleyicileri, `sigreturn` — **L** ✅ (32 sinyal, engelleme/bekleyen, SA_RESTART, alarm, FPU korunur, SIGPIPE/SIGTTIN; `kill -l`)
- [x] İş denetimi: Ctrl+Z, `fg`, `bg`, süreç grupları — **M** ✅ (`jobs -l`, `kill %1`, `wait %1`, kapanışta SIGHUP)
- [x] `exec` (süreç görüntüsünü değiştirme), ortam değişkenleri çekirdekte — **M** ✅ (çok iş parçacıklı exec, `SPAWN_EX`, `/bin/env`, `export`, PATH araması)
- [x] Dosya eşleme (`mmap` ile dosya), paylaşılan bellek — **L** ✅ (memfd, adlı shm, MAP_SHARED/PRIVATE, mprotect + çalıştırılabilir bellek, /proc/shm)
- [x] Kullanıcılar ve izinler: uid/gid, dosya kipleri, `login`, `su` — **L** ✅ (gerçek/etkin kimlik, ek gruplar, setuid, yapışkan /tmp, SHA-256 tuzlu parola, `passwd`, `useradd`, `id`, `chmod`, `chown`, otomatik giriş)
- [x] Güvenlik: ASLR, SMAP, kullanıcı yığını koruma sayfası, sistem çağrısı işaretçi denetimi gözden geçirmesi — **M** ✅ (programlar static PIE; kod, yığın ve mmap tabanı her süreçte rastgele, `aslr=0` ile kapatılabilir; SMAP açık, tüm kullanıcı belleği erişimi hata düzeltmeli `copy_user` üzerinden; yığın altında koruma boşluğu)
- [x] C kütüphanesi (`liblarp-c`: stdio, string, malloc, POSIX alt kümesi) ve C programları için çapraz derleme — **XL** ✅ (`userspace/libc`: Rust tarafı malloc/sistem çağrıları/strtod/libm, C tarafı stdio/printf/scanf/string/time/setjmp; 30 başlık; `tools/larp-cc` çapraz derleyici; `ctest` 114 denetim; `/usr/include` ve `/usr/lib/libc.a` initrd'de)
- [x] İlk taşımalar: Lua yorumlayıcısı, TCC (Larp üzerinde C derlemek) — **L** — Lua 5.4.7 (`lua`, `luac`) ve TinyCC 0.9.28rc: `tcc -o` statik çalıştırılabilir üretir, `tcc -run` bellekte çalıştırır; başlıklar `/usr/include`, `/usr/lib/tcc`

### Aşama 17 — Kalıcı sistem ve kurulum
- [x] ext2 okuma/yazma (izinler, sembolik bağlar) — **L** ✅ (`kernel/src/fs/ext2.rs`: 1/2/4 KiB blok, üç düzey dolaylı blok, seyrek dosya, hızlı/bloklu sembolik bağ, sabit bağ, yetim inode, setgid dizin, htree dizinleri doğrusal; bilinmeyen ro_compat → salt okunur; temiz kapanış işareti. VFS: sembolik bağ izleme, `ln`, `readlink`, `lstat`; test: mke2fs görüntüsü + fstest + ana makinede e2fsck)
- [x] Kökün diskte olması; `/etc`, `/home` ayarları kalıcı — **M** ✅ (`root=PARTUUID=…|LABEL=…|vda3` ile ext2 kök; bulunamazsa initrd ile devam; kapanışta temiz işaret)
- [x] `kur`: Larp'ı diske kuran program (GPT, EFI bölümü + Limine, ext2 kök) — kullanıcı onayı ve "diski sil" uyarısıyla — **L** ✅ (EFI 64 MiB + BIOS önyükleme 1 MiB + ext2 kök; çekirdek `/proc/cekirdek`'ten, Larp için derlenmiş `limine bios-install`; test: kurulu diskten UEFI ve BIOS ile açılış, kalıcılık, e2fsck)
- [x] `bolum`: bölüm tablosu görüntüleme/oluşturma aracı, `mkfs.fat`, `mkfs.ext2` — **M** ✅ (GPT oluştur/ekle/sil, çekirdeğe yeniden okutma; `mkfs -t ext2|fat`; ortak kod `liblarp::disk`)
- [x] Sayfa önbelleği: ext2 dosya içerikleri 4 KiB sayfalarda; ardışık okumada 128 KiB önden okuma, birleştirilmiş büyük G/Ç, gecikmeli yazma (`kpaged`, 5 sn / `sync` / ayırma), belleğin yarısıyla sınırlı, bellek azalınca LRU ile küçülme (sayfa hatası ve sistem çağrısı yolunda da), `free`'de "önbellek" sütunu
- [x] Takas (swap) bölümü ve dosyası — **L** ✅ (Linux SWAPSPACE2 biçimi; bölüm ya da ext2 dosyası, dosya blokları `swapon`'da eşlenir ve dosya etkinken yazılamaz; `kswapd` önce önbelleği küçültür sonra az kullanılan anonim sayfaları yazar; yazılan sayfalar G/Ç bitene kadar takas önbelleğinde; `mkswap`, `swapon`, `swapoff` (sayfaları geri okur), `free` ve `/proc/takas`; test: 160 MiB bellekte 150 MiB'lık `stress` doğrulaması). Bu sırada bulunan hata: uyuyan `Mutex::try_lock` başarısız olunca başka görevin tuttuğu kilidi açıyordu (sayfa önbelleğinde çift bırakma, ext2 G/Ç hataları); kilit sahibi denetimi eklendi

### Aşama 18 — Kabuk ve araçlar
- [x] lsh betik dili: `if/elif/else`, `for`/`for ((;;))`, `while`/`until`, işlevler (`local`, `return`), `$(...)`, `case`, aritmetik `$((...))`, `${a##desen}` gibi parametre işlemleri, heredoc, `read`, `printf`, `test`/`[`, `set -e/-x/-u` — **L** ✅ (betik testi bash çıktısıyla karşılaştırılır)
- [x] Yeni araçlar: `tar` (ustar, gzip'li, uzun adlar), `gzip`/`gunzip`/`zcat` (kendi DEFLATE sıkıştırıcı/açıcımız, `liblarp::deflate`), `diff` (Myers, `-u`, `-r`), `sed` (adresler, `s///`, tutma alanı, dallar, `-i`), `xargs`, `cut`, `tr`, `env`, `watch`, `time`; düzenli ifadeler geri başvuru ve BRE/ERE destekli — **L** ✅ (araçlar testi GNU çıktısıyla karşılaştırılır)
- [x] `yardim`: her komut için Türkçe kılavuz sayfaları — **M** ✅ (`/usr/share/yardim` altında 105 sayfa; `yardim -k` ad/özet, `yardim -a` tam metin araması; uzun sayfalar `less` ile; sayfası olmayan komut için `--help`; test: her programın sayfası var)
- [x] `ntp`: saati ağdan eşitleme (açılışta otomatik) — **S** ✅ (SNTP, en az gecikmeli yanıt seçilir, 2036 çağ geçişi; `/etc/ntp.conf`; init açılışta arka planda çalıştırır; çekirdekte `SETTIME` ve RTC'ye yazma; `date -a` ile elle ayar; test: ana makinedeki sahte SNTP sunucusu)

### Aşama 19 — Masaüstü 2.0
- [x] **Pencere protokolü**: uygulamalar ayrı süreç olur, `masa` ile paylaşılan bellek + soket üzerinden konuşur (bir uygulama çökünce masaüstü çökmez; herkes GUI programı yazabilir) — **XL** ✅ (çekirdekte yerel akış soketleri: adlı dinleyici, bağlanma/kabul, tanımlayıcı aktarımı, karşı süreç kimliği; `gui` kütüphanesi: çizim, tema, simgeler, `App` arayüzü, ikili protokol (`gui::proto`), istemci döngüsü (`gui::client::run`); pencere içeriği memfd'de, hasar bildirimiyle kopyalanır; Terminal, Dosyalar, Sistem İzleyici, Hesap Makinesi ve Hakkında ayrı programlar (`ucbirim`, `dosyalar`, `izleyici`, `hesap`, `hakkinda`); yanıt vermeyen uygulama 3 sn sonra sonlandırılır; bildirim balonu; test: terminalden başlatma, `kill -9` sonrası masaüstünün yaşaması, oturum kapanınca uygulamaların çıkması)
- [x] `liblarp::gui`: düğme, metin kutusu, liste, kaydırma çubuğu, menü gibi bileşenler — **L** ✅ (`gui::widgets`: düğme, metin kutusu (seçim, sözcük atlama, parola kipi, pano), çok satırlı düzenleyici (geri al/yinele, arama, satır numaraları), liste, kaydırma çubuğu, menü ve menü çubuğu, onay kutusu, anahtar, kaydırıcı, sekmeler, ileti kutusu, dosya aç/kaydet penceresi)
- [x] Orantılı yazı tipi: kendi TrueType çizicimiz, birden çok boyut, kalın/italik — **L** ✅ (`gui::ttf`: tablo okuma, cmap 4/12, basit ve bileşik glifler, GPOS çift ayarıyla karakter aralığı, işaretli alan biriktirmeli kenar yumuşatma, 1/4 piksel altı konum, glif önbelleği; `gui::text`: yerleşim, eksik karakterlerde bitmap yedeği, italik dosyası yoksa eğik çizim; masaüstü ve uygulamalar Instrument Sans (OFL) kullanır, terminal eşaralıklı kalır)
- [x] Resim çözücüler: BMP, PNG (inflate), JPEG (temel) → resim görüntüleyici, duvar kâğıdı seçimi — **L** ✅ (`gui::image`: PNG tüm renk türleri/derinlikleri, tRNS, Adam7, PNG yazıcı; JPEG temel ve aşamalı (`gui::jpeg`; yeniden başlatma işaretleri, her alt örnekleme, CMYK); BMP 1–32 bit; PPM; ölçekleme; ana makinede PIL ile karşılaştırıldı: PNG/BMP birebir, JPEG en çok ±3; `resim` görüntüleyici: yakınlaştırma, kaydırma, döndürme, klasörde gezinme, duvar kâğıdı yap; masaüstü duvar kâğıdı JPEG/PNG'den kaplanarak çizilir)
- [x] Uygulamalar: Ayarlar (klavye, ses, ağ, ekran, saat dilimi, duvar kâğıdı), Not Defteri (GUI editör), Müzik çalar (WAV, FLAC), Saat/Takvim, Ekran görüntüsü aracı — **L** ✅ (`ayarlar`: görünüm/duvar kâğıdı önizlemeleri, ses, klavye düzeni, saat dilimi, ağ, ekran ve kilit, makine adı ve parola; elle ağ ayarı (`/etc/ag`); ayrıcalıklı değişiklikler setuid `sistemayar` yardımcısıyla; `notdefteri`; `muzik`: kendi FLAC çözücümüz (`liblarp::audio`, ffmpeg ile bit bit aynı, arama), WAV, kapak resmi ve etiketler, spektrum, karıştırma/tekrar; `saat`: analog saat, dünya saatleri, takvim ve tatiller, alarm (erteleme), kronometre (turlar), zamanlayıcı; `ekrangoruntusu`: tüm ekran/etkin pencere/bölge, gecikme, önizleme, kaydet/kopyala/sürükle; `dosyalar` 2.0: kenar çubuğu, ızgara/liste, resim önizlemeleri, çoklu seçim, kopyala/kes/yapıştır, yeniden adlandır, sil, arama, özellikler)
- [x] Pano (kopyala/yapıştır), dosya sürükle-bırak, bildirimler, pencere yaslama (snap), sanal masaüstleri, kilit ekranı — **L** ✅ (masaüstü panosu: metin kutuları, Not Defteri, terminal (fareyle seçim, Ctrl+Shift+C/V, orta düğme), Dosyalar (yollar metin olarak da kopyalanır); sürükle-bırak: Dosyalar'dan klasörlere/kenar çubuğuna taşıma, başka pencerelere (Müzik listesi, Not Defteri, Resim, terminal) ve masaüstüne (uygun uygulamayla açar), dışarıdan Dosyalar'a bırakma kopyalar; bildirim balonları; Super+oklar ile yaslama ve kenara sürükleyince önizleme; 4 sanal masaüstü (Super+1..4, Ctrl+Alt+oklar, panelde sayfa düğmeleri); kilit ekranı (Super+L, boşta kilit süresi, parola `kilitac` ile doğrulanır))
- [x] DOOM — **L** ✅ (Crispy Doom 7.2.0 + Freedoom 0.13.0: `doom`, `doom-ayar`; C kütüphanesinde `<larp/pencere.h>` ile pencere/tam ekran, yakalanmış fare, ses; masaüstünde tam ekran pencere ve kare onayı; yerel ağda 4 kişilik oyun, UDP yayını artık bütün arayüzlere gider; test: `doom`, `doom-ağ`)

### Aşama 20 — İnternet
- [x] Kriptografi: SHA-256, HMAC, X25519, ChaCha20-Poly1305, AES-GCM, RSA/ECDSA doğrulama — **L** ✅ (`liblarp::crypto`: SHA-256/384/512, HMAC, HKDF, ChaCha20-Poly1305, AES-128/256-GCM (sabit zamanlı), X25519, P-256 ECDH, RSA PKCS#1 v1.5 ve PSS, ECDSA P-256/P-384 doğrulama ve imzalama, SHA-1 (yalnızca OCSP CertID); `make unit`: RFC örnekleri + python3-cryptography vektörleri)
- [x] TLS 1.3 istemcisi + sertifika doğrulama → `fetch https://...` — **XL** ✅ (`liblarp::tls`: X25519 ve HelloRetryRequest ile P-256; ChaCha20-Poly1305, AES-128-GCM, AES-256-GCM-SHA384; ECDSA ve RSA-PSS sunucu imzaları; X.509 zinciri, geçerlilik tarihleri, SAN/joker ad denetimi; zımbalanmış OCSP yanıtı doğrulanır, iptal reddedilir; oturum sürdürme (NewSessionTicket → PSK, bilet `~/.tls-oturum`'da güven ayarına bağlı saklanır); KeyUpdate; kökler `/etc/ssl/certs.pem` (Mozilla). Testler: ana makinede ve QEMU'da `openssl s_server`'a karşı; `fetch -x` / `https_proxy` ile vekil (CONNECT) üzerinden Larp'ın içinden pypi.org, www.lua.org ve github.com'a gerçek bağlantı denendi. AES ve GHASH tablosuz/dallanmasız; P-256/P-384 ECDH sabit zamanlı (maskeli Montgomery aritmetiği, sabit uzunluklu merdiven). Zımba yoksa sertifikadaki OCSP yanıtlayıcısına sorulur (`fetch -R`: denetlenemezse reddet). İstemci sertifikaları: ECDSA (RFC 6979) ve RSA-PSS imzalama, SEC1/PKCS#1/PKCS#8 anahtarlar, `fetch -E/-K`. 0-RTT erken veri: `fetch -0`, reddedilirse yeniden gönderim)
- [x] HTTP/1.1 (kalıcı bağlantı, chunked), `httpd`'de CGI benzeri betikler — **M** ✅ (`liblarp::http`: başlık/gövde kuralları, chunked, tamponlu okuyucu; httpd bağlantı başına iş parçacığı, kalıcı bağlantı, ardışık istekler, chunked POST, dosyaları parça parça gönderme, /cgi-bin/ altında CGI (ELF ya da lsh betiği, chunked akış); fetch HTTP/1.1, chunked, yönlendirme, -O ile birden çok URL'de tek bağlantı, -d ile POST)
- [x] Metin tabanlı web tarayıcısı (`gez`) — **XL** ✅ (`liblarp::web`, yalnızca core/alloc: adres çözme + punycode, karakter kümeleri (UTF-8/16, Windows-125x, ISO-8859-x, KOI8-R), hoşgörülü HTML ağacı ve 2231 adlı karakter, belge içi CSS alt kümesi, tablo/liste/form yerleşimi, çerezler. `gez`: http/https, yönlendirme, gzip/chunked, kalıcı bağlantı, vekil, OCSP; geçmiş, yer imleri, sayfada arama, GET/POST formları, yarım bloklarla resimler, kaydetme, kaynak ve bilgi sayfaları; `gez -d` düz metin dökümü. Testler: `make unit`'te 13 test (4000 rastgele bozuk belge dahil), QEMU'da ana makinedeki HTTP/HTTPS sunucusuna karşı tam ekran gezinme; vekil üzerinden nodejs.org ve hex.pm denendi)
- [x] `gez`'in grafik sürümü (orantılı yazı tipi, sayfa içinde resimler) — **XL** ✅ (`tarayici`. Motor `liblarp::web`'de, yalnızca core/alloc: `selector` (`:has`, `:is`, `:nth-*`), `style` (basamaklama, `@media`/`@supports`/`@layer`/`@import`, iç içe kurallar, değişkenler, `calc`, sayaçlar), `boxes`, `flow` (blok, satır içi, yüzen, konumlu, flex, grid, tablo), `paint` (katmanlar, yapışkan ve sabit kutular, çizim listesi, tıklama yeri); `gui::webview` çizer, `gui::svg` ve `gui::gif` yeni çözücüler. Liberation ve DejaVu yazı tipleri. Program: sekmeler, geçmiş, `gez` ile ortak yer imleri, GET/POST formları, metin seçme, sayfada arama, indirme, yakınlaştırma, 4 iş parçacığıyla yükleme. Güvenlik: web sayfası `file:` ve iç sayfaları açamaz, parola http ile giderken sorulur. Yok: web yazı tipleri (WOFF2), WebP, CSS döndürme/animasyonları, dosya gönderme, ses/video. Testler: `make unit`'te 16 test (1500 rastgele sayfa dahil), QEMU'da klavyeyle uçtan uca gezinme; Chromium ile yan yana ve vekil üzerinden nodejs.org, hex.pm, pypi.org ile karşılaştırıldı)
- [x] TLS 1.2 istemcisi: yalnızca eski sürümü konuşan siteler için — **L** ✅ (`liblarp::tls::v12`: yalnızca ECDHE + AEAD takımları (ChaCha20-Poly1305, AES-128/256-GCM), genişletilmiş ana sır, sürüm düşürme denetimi, zımbalanmış OCSP, istemci sertifikası; CBC, RSA anahtar değişimi, SHA-1 imzası, yeniden el sıkışma ve 1.2 oturum sürdürme yok. Testler: ana makinede ve QEMU'da `openssl s_server -tls1_2`'ye karşı)
- [x] Kriptografik rastgele üreteç — **M** ✅ (`kernel/src/rng`: ChaCha20, hızlı anahtar silme, SHA-256 havuzu; RDSEED/RDRAND, saat titreşimi ve kesme anları; hazır olmadan `/dev/random` bekler; kurulu sistemde açılışlar arası tohum: `/etc/rastgele-tohum`)
- [x] TCP pencere ölçekleme (RFC 7323) — **M** ✅ (sınırlar gerektikçe 64 KiB'tan 2 MiB'a büyür, tamponlar belleğin 1/8'iyle sınırlı; `tcp.rs` ana makinede benzetimli hat üzerinde sınanır; QEMU'da, Linux'a karşı 100 ms gecikmede 0,6 → 4,7 MB/s)
- [x] TCP SACK — **M** ✅ (`tcpsack`: aralık listesi ve kayıp hesabı, RFC 6675 kurtarma + PRR; `cubic`: kayıptan sonra CUBIC büyümesi; benzetimle 40 dağınık kayıp ve uydurma blok testleri)
- [x] IPv6 — **L** ✅ (`ip6`, `ip6wire`: komşu bulma, adres denetimi, SLAAC, RDNSS, MLDv2, ICMPv6, yol MTU'su, parçalama; TCP/UDP/soketler tek adres türüyle iki sürümü de taşır; AAAA, `ping`, `fetch`, `httpd`, `gez`). Yok: DHCPv6, elle IPv6 ayarı, yönlendirme iletileri
- [x] DHCP: kira yenileme, süresiz deneme, kablo takılınca yeniden sorma, birden çok kart (`dhcpwire` durum makinesi)
- [x] Tarayıcıda JavaScript — **XL+** ✅ (`userspace/js`: kendi motoru, test262 ile ölçülür; `tarayici/betik`: DOM, olaylar, `fetch`, geçmiş, depo, gözlemciler, modüller; React, Vue, Preact, Alpine, htmx, jQuery ve D3 ile denendi; F12 konsolu; bkz. `docs/javascript.md`). Yok: BigInt, iframe, gölge DOM, WebGL, işçiler, WebSocket
- [x] Güncel web biçimleri — **L** ✅ (Brotli: `liblarp::brotli`; WOFF/WOFF2: `gui::woff`, `@font-face`, `FontFace`, bitişik harfler; WebP: `gui::webp`, kayıplı ve kayıpsız, çıktısı libwebp ile bayt bayt aynı; hareketli WebP ve GIF. Eksik: CFF çizgili yazı tipleri)
- [x] SSH istemcisi ve sunucusu (`ssh`, `scp`, `sshd`, `ssh-keygen`) — **XL**
- [x] git (`git`): nesne ve paket biçimi, birleştirme, rebase, http/ssh/yerel uzak depolar, sunucu yanı — **XL**
- [x] PDF okuyucu (`pdf`) — **XL** ✅ (`gui::pdf`: bozuk dosya onarımı, şifreleme (RC4, AES-128/256), Type 1/CFF/TrueType/Type 3 yazı tipleri, renk uzayları, desenler, 7 tür renk geçişi, karışım kipleri, yumuşak maskeler, CCITT/JBIG2/JPEG 2000; 1136 örnek belgede poppler'la karşılaştırıldı). Yok: form doldurma, imza denetimi
- [ ] Wi-Fi: donanım yazılımı (firmware) ve WPA2 gerektirdiği için en son ve isteğe bağlı — **XL+**

### Sürekli işler
- [x] İngilizce README ve `docs/` altında mimari belgeleri (bellek, zamanlayıcı, VFS, ağ yığını) ✅ (`README.en.md`, `docs/memory.md`, `docs/scheduler.md`, `docs/vfs.md`, `docs/network.md`)
- GitHub sürümleri: etiketlenen her sürümde hazır ISO
- Ekran görüntülerinin güncel tutulması

## Geliştirme

```sh
make run          # UEFI ile QEMU'da çalıştır (pencere)
make run-bios     # BIOS ile QEMU'da çalıştır
make run-headless # Pencere yok, seri çıktı terminalde
make iso          # larp.iso üret
```

Gerçek PC'de denemek için `larp.iso` dosyasını USB'ye yaz (ör. `dd` veya Rufus/balenaEtcher, DD modu).
