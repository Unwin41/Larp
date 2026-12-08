# Larp

x86_64 PC'ler için Rust ile sıfırdan yazılan işletim sistemi.

![Larp açılış ekranı](docs/screenshots/boot-uefi.png)

## Durum

**Aşama 2 / 12** tamamlandı. Larp şu anda:

- Limine ile **UEFI ve BIOS** üzerinden açılıyor
- Higher-half kernel olarak çalışıyor (`0xffffffff80000000`)
- COM1 seri portuna renkli log yazıyor
- Framebuffer üzerinde anti-aliased, **Türkçe karakter destekli** bir metin konsolu çiziyor (ANSI renkleri)
- Bellek haritasını, firmware ve ekran bilgisini okuyor
- Hata durumunda ayrıntılı bir panik ekranı gösteriyor

Yol haritasının tamamı için [PLAN.md](PLAN.md) dosyasına bakın.

## Derleme

Gerekenler: `rustup`, `make`, `git`, `xorriso`, bir C derleyicisi, `qemu-system-x86_64`, OVMF (UEFI için).

```sh
# Ubuntu/Debian
sudo apt install make git xorriso gcc qemu-system-x86 ovmf

make run          # UEFI ile QEMU'da çalıştır
make run-bios     # BIOS ile çalıştır
make run-headless # Pencere yok, seri çıktı terminalde
make release      # optimize derleme + ISO
```

Doğru nightly sürümü `rust-toolchain.toml` sayesinde otomatik kurulur. Limine ilk derlemede `build/` klasörüne indirilir.

## Gerçek donanımda deneme

`make` ile oluşan `larp.iso` dosyasını bir USB belleğe yazın (Linux'ta `dd`, Windows'ta Rufus'ta **DD modu** veya balenaEtcher). Hem UEFI hem eski BIOS'lu bilgisayarlarda açılır. UEFI'de Secure Boot kapalı olmalıdır.

## Proje yapısı

```
kernel/src/
├── main.rs              giriş noktası (kmain)
├── boot.rs              Limine istekleri
├── panic.rs             panik ekranı
├── logger.rs            log arka ucu (seri + ekran)
├── arch/x86_64/         port G/Ç, CPU yardımcıları
└── drivers/
    ├── serial.rs        16550 UART
    ├── framebuffer.rs   piksel çizimi, renk formatları
    └── console.rs       metin konsolu, ANSI kaçış dizileri
```
