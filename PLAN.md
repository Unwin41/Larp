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
- [x] ext2 (okuma/yazma; ayrıntılar Aşama 17'de)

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
- [ ] Sayfa önbelleği (dosya içerikleri için), takas (swap) dosyası — **L**

### Aşama 18 — Kabuk ve araçlar
- [x] lsh betik dili: `if/elif/else`, `for`, `while`, işlevler, `$(...)`, `case`, aritmetik `$((...))` — **L** ✅ (`until`, `break`/`continue N`, `return`, `local`, `shift`, `read`, yerleşik `test`/`[`, `$#`/`"$@"`, tırnaksız genişletmede sözcük bölme, ters tırnak; komut yerine koyma kabuğun içinde çalışır, çıktı geçici dosyada toplanır; etkileşimli kipte kapanmamış blokta `> ` devam istemi; Ctrl+C döngüyü keser; boru hattındaki işlevler tanımlar ve değişkenlerle alt kabukta çalışır)
- [x] Yeni araçlar: `tar`, `gzip`/`gunzip` (inflate/deflate), `diff`, `sed`, `xargs`, `cut`, `tr`, `env`, `watch`, `time` — **L** ✅ (`liblarp::deflate`: inflate + LZ77/dinamik Huffman deflate, gzip/zlib, CRC-32/Adler-32; `liblarp::regex` yeniden yazıldı: gruplar, `|`, `{m,n}`, POSIX sınıfları, geri başvuru, BRE/ERE, doğrusal zamanlı geri izleme; tar USTAR + GNU/pax uzun ad, gzip, güvenli açma; diff Myers + birleşik biçim + `-r`; sed adresler/aralıklar/bloklar/etiketler/tutma alanı/`-i`)
- [x] `yardim`: her komut için Türkçe kılavuz sayfaları (`/usr/share/man`) — **M** ✅ (109 sayfa, `tools/gen-man.py` ile üretilir; konu sayfaları: lsh, betik, masaustu, giris; `yardim -k` arama, yazım hatasına öneri; test: /bin'deki her programın sayfası var)
- [x] `ntp`: saati ağdan eşitleme (açılışta otomatik) — **S** ✅ (SNTP v4; `CLOCK_SET` sistem çağrısı RTC'ye de yazar; init açılışta `ntp --acilis` çalıştırır, `/etc/ntp` ile sunucu seçilir ya da `kapali`; test: ana makinede sahte SNTP sunucusu)

### Aşama 19 — Masaüstü 2.0
- [ ] **Pencere protokolü**: uygulamalar ayrı süreç olur, `masa` ile paylaşılan bellek + soket üzerinden konuşur (bir uygulama çökünce masaüstü çökmez; herkes GUI programı yazabilir) — **XL**
- [x] `liblarp::gui`: düğme, metin kutusu, liste, kaydırma çubuğu, menü gibi bileşenler — **L** ✅ (`gui` özelliğiyle açılır: çizim katmanı, palet, olaylar ve bileşenler — düğme, odak halkası, kaydırıcı, anahtar, seçenek grubu, metin kutusu, liste, kaydırma çubuğu; Dosyalar listesi ve Ayarlar bunları kullanıyor. Menü bileşeni henüz masa'nın başlat menüsünde)
- [x] Orantılı yazı tipi: kendi TrueType çizicimiz, birden çok boyut, kalın/italik — **L** ✅ (`liblarp::gui::ttf`: glyf ikinci derece eğriler ve bileşik glifler, cmap 4/12, hmtx, kern; alan biriktirmeli kenar yumuşatma; eğik çizimle italik; glif önbelleği. Arayüz DejaVu Sans (Latin + Türkçe alt kümesi, `/usr/share/fonts`) ile, terminal ve düzenleyici eşaralıklı bitmapte. `make unit`: 25 glifin kutusu ±2 px, mürekkebi fontTools alanının %2'si içinde)
- [x] Resim çözücüler: BMP, PNG (inflate), JPEG (temel) → resim görüntüleyici, duvar kâğıdı seçimi — **L** ✅ (`liblarp::image`: PNG her renk türü/bit derinliği, tRNS, Adam7, CRC denetimi ve PNG kodlayıcı; JPEG temel + aşamalı Huffman, her alt örnekleme (çift doğrusal büyütme), yeniden başlatma işaretleri, gri/YCbCr/Adobe CMYK; BMP 1/4/8/16/24/32 bit, BITFIELDS. `make unit`: Pillow'un çözdüğü 32 örnekle karşılaştırma (kayıpsızlar birebir, JPEG ortalama fark < 0,5) ve rastgele bozma. Masaüstünde Resimler uygulaması (←/→, sığdır/1:1, sürükleyerek kaydırma, duvar kâğıdı yap), Dosyalar'dan açma, Ayarlar'da resimli duvar kâğıdı (`/usr/share/duvar`: üç özgün çizim), `resim` komutu)
- [x] Uygulamalar: Ayarlar (klavye, ses, ağ, ekran, saat dilimi, duvar kâğıdı), Not Defteri (GUI editör), Müzik çalar (WAV, FLAC), Saat/Takvim, Ekran görüntüsü aracı — **L** ✅ Not Defteri (seçim, pano, geri al/yinele, bul, aç/farklı kaydet, girinti koruma); Müzik (`liblarp::audio`: WAV ve FLAC — sabit/LPC öngörü, Rice, kanal ilişkisizleştirme, CRC; ffmpeg ile kodlanmış 12 örnek birebir çözülür; iş parçacığında çalma, atlama, sonraki parça; `/usr/share/muzik`'te iki özgün parça; `play` FLAC da çalar); Saat ve Takvim (analog saat, ay takvimi); Ekran görüntüsü (Print Screen → `~/Resimler/ekran-…png`); Ayarlar ✅ (görünüm/duvar kâğıdı tonu ve resmi, ses, klavye, saat dilimi + NTP, ekran ölçeği; /etc'ye yazanlar `su` ile terminalde; ağ bölümü arayüz durumunu canlı gösterir, eth0'ı DHCP ya da elle (adres/önek, ağ geçidi, DNS) yapılandırır ve bağlantıyı sınar; çekirdekte NETCONF sistem çağrısı, `ifconfig ethN ADRES/ÖNEK gw .. dns ..` / `ifconfig ethN dhcp`, açılışta `/etc/ag`)
- [x] Pano (kopyala/yapıştır), dosya sürükle-bırak, bildirimler, pencere yaslama (snap), sanal masaüstleri, kilit ekranı — **L** ✅ (`liblarp::gui::clipboard`; Not Defteri, metin kutuları ve terminal seçimi; Dosyalar'dan pencerelere sürükle-bırak (aç / yol yaz / kopyala); sağ üstte bildirimler, `bildir` komutu; Super+ok ve kenara sürüklemeyle yaslama; dört sanal masaüstü (Ctrl+Alt+ok, panel göstergesi); Super+L kilit ekranı, parola setuid `dogrula` ile)
- [x] Kendi tasarımımız küçük oyunlar — **M** ✅ (Solucan: hızlanan yılan türü oyun; Eşle: renk/şekil çiftlerini bulma; rekorlar ~/.masa'da; masa'ya canlandırma zamanlayıcısı `frame_ms`)

### Aşama 20 — İnternet
- [x] Kriptografi: SHA-256, HMAC, X25519, ChaCha20-Poly1305, AES-GCM, RSA/ECDSA doğrulama — **L** ✅ (`liblarp::crypto`: SHA-256/384/512, HMAC, HKDF, ChaCha20-Poly1305, AES-128/256-GCM (sabit zamanlı), X25519, P-256 ECDH, RSA PKCS#1 v1.5 ve PSS, ECDSA P-256/P-384 doğrulama ve imzalama, SHA-1 (yalnızca OCSP CertID); `make unit`: RFC örnekleri + python3-cryptography vektörleri)
- [x] TLS 1.3 istemcisi + sertifika doğrulama → `fetch https://...` — **XL** ✅ (`liblarp::tls`: X25519 ve HelloRetryRequest ile P-256; ChaCha20-Poly1305, AES-128-GCM, AES-256-GCM-SHA384; ECDSA ve RSA-PSS sunucu imzaları; X.509 zinciri, geçerlilik tarihleri, SAN/joker ad denetimi; zımbalanmış OCSP yanıtı doğrulanır, iptal reddedilir; oturum sürdürme (NewSessionTicket → PSK, bilet `~/.tls-oturum`'da güven ayarına bağlı saklanır); KeyUpdate; kökler `/etc/ssl/certs.pem` (Mozilla). Testler: ana makinede ve QEMU'da `openssl s_server`'a karşı; `fetch -x` / `https_proxy` ile vekil (CONNECT) üzerinden Larp'ın içinden pypi.org, www.lua.org ve github.com'a gerçek bağlantı denendi. AES ve GHASH tablosuz/dallanmasız; P-256/P-384 ECDH sabit zamanlı (maskeli Montgomery aritmetiği, sabit uzunluklu merdiven). Zımba yoksa sertifikadaki OCSP yanıtlayıcısına sorulur (`fetch -R`: denetlenemezse reddet). İstemci sertifikaları: ECDSA (RFC 6979) ve RSA-PSS imzalama, SEC1/PKCS#1/PKCS#8 anahtarlar, `fetch -E/-K`. 0-RTT erken veri: `fetch -0`, reddedilirse yeniden gönderim)
- [x] HTTP/1.1 (kalıcı bağlantı, chunked), `httpd`'de CGI benzeri betikler — **M** ✅ (`liblarp::http`: başlık/gövde kuralları, chunked, tamponlu okuyucu; httpd bağlantı başına iş parçacığı, kalıcı bağlantı, ardışık istekler, chunked POST, dosyaları parça parça gönderme, /cgi-bin/ altında CGI (ELF ya da lsh betiği, chunked akış); fetch HTTP/1.1, chunked, yönlendirme, -O ile birden çok URL'de tek bağlantı, -d ile POST)
- [ ] Metin tabanlı web tarayıcısı (`gez`: HTML → biçimli metin, bağlantılar) ve sonra grafik sürümü — **XL**
- [ ] IPv6 (SLAAC, ICMPv6, ND) — **L**
- [ ] SSH istemcisi — **XL**
- [ ] Wi-Fi: donanım yazılımı (firmware) ve WPA2 gerektirdiği için en son ve isteğe bağlı — **XL+**

### Sürekli işler
- İngilizce README ve `docs/` altında mimari belgeleri (bellek, zamanlayıcı, VFS, ağ yığını)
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
