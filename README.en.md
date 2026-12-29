# Larp

[Türkçe](README.md) · [Architecture docs](docs/) · [Development plan](PLAN.md) (Turkish)

An operating system for x86_64 PCs, written from scratch in Rust. It has its
own kernel, drivers, file systems, TCP/IP stack, TLS client, shell, text editor
and windowed graphical desktop. It is not built on an existing operating system
kernel or framework. The parts that come from elsewhere are listed under
[Third-party parts](#third-party-parts).

The interface and the manual pages are available in Turkish and English: choose
"Larp (English)" in the boot menu or change it in Settings. Some command names,
the kernel log and the source comments are in Turkish.

![Larp demo: boot, desktop, compiling C and browser](docs/screenshots/larp-demo.gif)

## Try it now

To try Larp without building it, open the ready-made ISO (60 MB) from the
[latest release](https://github.com/Unwin41/Larp/releases/latest) in QEMU:

```sh
curl -LO https://github.com/Unwin41/Larp/releases/download/v1.1.0/larp-v1.1.0.iso
qemu-system-x86_64 -M q35 -cpu max -m 1G -smp 2 -cdrom larp-v1.1.0.iso -nic user,model=e1000e
```

It boots straight into the graphical desktop. If you have a US keyboard, open
the terminal and type `keymap us`. On Linux, adding `-accel kvm` makes it
faster. For a text console only, choose "metin konsolu" in the boot menu.

## DOOM

![DOOM on Larp: starting it from the desktop, playing, and a two-player game over the network](docs/screenshots/larp-doom.gif)

Yes, it runs DOOM. Start it from the desktop icon or type `doom`. There is
nothing to buy: the free [Freedoom](https://freedoom.github.io) game data ships
with the ISO. Music and sound, full screen, saved games, 60 frames per second
and network games for up to four players all work. If you own the original game,
put `doom.wad` in `~/.config/doom`. See the
[porting notes](userspace/ports/doom/LARP.md) (in Turkish) for the details.

## Screenshots

![Larp desktop](docs/screenshots/desktop-network.png)

| | |
|---|---|
| ![File manager](docs/screenshots/desktop.png) | ![Applications](docs/screenshots/desktop-apps.png) |
| ![Shell](docs/screenshots/shell.png) | ![Editor](docs/screenshots/editor.png) |
| ![Graphical browser](docs/screenshots/browser-graphical.png) | ![Text browser](docs/screenshots/browser.png) |

About 35,500 lines of Rust in the kernel and 72,000 in userspace (blank lines
and comments included; the ported Lua, TinyCC and DOOM C sources are not counted) ·
117 Rust programs · 93 system calls

## Features

**Kernel**
- UEFI and BIOS boot (Limine), higher-half kernel, W^X, NX/SMEP/SMAP/UMIP, ASLR
- Buddy and slab allocators, own page tables, demand paging, swap (partition or file), PAT (write-combining framebuffer)
- SMP: all cores, preemptible kernel, priority scheduler with per-CPU run queues, IPIs
- ACPI: tables and an AML interpreter (power button, lid, battery), local/I/O APIC, HPET/TSC clock, RTC
- Ring 3 processes and threads, signals, job control, pipes, `poll`, pseudo terminals (PTY), local sockets, shared memory
- Users and permissions: uid/gid, file modes, setuid, `login`, `su`, `passwd`
- Panic screen with register dump and symbolized stack trace

**File systems and storage**
- VFS; ramfs (root and `/tmp`), initramfs (tar), devfs, procfs (`/proc/net`, `/proc/sound`, `/proc/tasks`, ...)
- ext2 read/write (permissions, symbolic and hard links), FAT32 read/write (long names, Turkish characters)
- MBR/GPT partitions, automatic mounting (`/mnt/<disk>`), 4 KiB write-back block cache, page cache for ext2
- AHCI (SATA), NVMe, virtio-blk, USB mass storage (hot plug)
- `kur` (installs Larp to a disk), `bolum` (GPT partitioning), `mkfs`, `mkswap`, `swapon`, `swapoff`

**Network**
- Drivers: Intel e1000/e1000e (8254x, 82574, 82579, I217/I218/I219), Realtek RTL8111/8168/8169/8136, virtio-net
- Ethernet, ARP, IPv4, IPv6 (neighbor discovery, SLAAC, MLDv2), ICMP, UDP, TCP (retransmit and fast retransmit, SACK, CUBIC, window scaling), loopback
- Automatic (DHCP) or manual (`/etc/ag`) addresses, cached DNS resolver, NTP time sync at boot
- TLS 1.3 and 1.2 client (X25519/P-256, ChaCha20-Poly1305, AES-GCM, ECDSA/RSA certificate chains, OCSP stapling, session resumption, Mozilla roots)
- `gez`: text-mode web browser (HTTPS, tables, forms, cookies, bookmarks, images in the terminal)
- `tarayici`: graphical web browser for the desktop, with its own CSS and layout engine (flex, grid, tables, floats, media queries, variables), web fonts (WOFF2), PNG/JPEG/WebP/GIF/SVG images, Brotli, tabs, forms, bookmarks, history, downloads, find in page and zoom; page JavaScript runs in an engine written for this project ([details](docs/javascript.md))
- Tools: `ifconfig`, `ping`, `host`, `fetch` (HTTP and HTTPS), `nc`, `httpd` (web server, CGI-like scripts), `netstat`, `ntp`
- SSH: client (`ssh`, `scp`, port forwarding) and server (`sshd`, SFTP), tested against OpenSSH in both directions. Ed25519, ECDSA and RSA keys, ChaCha20-Poly1305 and AES-GCM
- `git`: clone, commit, branches, merge, `rebase`, `stash`, `fetch`/`push` over https and ssh. Repositories use git's own format, and every change is tested side by side with the real git

**Sound**
- Intel HD Audio: codec discovery, output path setup, jack detection, HDMI/DP outputs, 48 kHz/16-bit stereo DMA, mixing across programs
- `play` (WAV; any sample rate and bit depth), `beep`, `volume`; boot sound and volume icon in the desktop

**Input**
- PS/2 keyboard and mouse (wheel), HID keyboard/mouse over USB (xHCI and EHCI, hubs)
- Turkish and English interface: the "Larp (English)" boot entry, Settings, `sistemayar dil en`, or `LANG=en command` for one program
- Turkish Q and US keyboard layouts (`keymap tr` / `keymap us`)

**Userspace**
- `lsh` shell: line editing, history, Tab completion, `|`, `>`, `>>`, `<`, `2>&1`, `&&`, `||`, job control (Ctrl+Z, `jobs`, `fg`, `bg`), variables, globbing
- Script language: `if`/`elif`/`else`, `while`/`until`, `for`, `case`, functions (`local`, `return`), `$(...)`, `$((...))`, parameter expansion, heredocs, `read`, `printf`, `test`/`[`, `set -e/-x/-u`
- `edit` (syntax highlighting, search/replace, undo), `less`, `top`
- Tools: `ls`, `cat`, `cp`, `mv`, `rm`, `grep`, `find`, `sort`, `sed`, `diff`, `cut`, `tr`, `xargs`, `tar`, `gzip`/`gunzip`, `watch`, `ps`, `kill`, `nice`, `df`, `mount`, `lspci`, `lsblk`, `dmesg`, `calc`, `larpfetch`, ...
- `yardim`: manual pages in Turkish and English (`yardim tar`, `yardim -k disk`)
- `liblarp`: Rust standard library for programs (files, processes, threads, terminal, network, sound, math)
- C library (`liblarp-c`), the `tools/larp-cc` cross compiler, Lua 5.4 and TinyCC: C programs compile and run on Larp
- `<larp/pencere.h>`: windows, keyboard, mouse and sound for C programs (example: `/usr/share/c/plazma.c`)
- `doom`, `doom-ayar`: DOOM (Crispy Doom) and its setup tool

**Graphical desktop (`masa`)**
- Damage-tracked compositor, anti-aliased drawing, shadowed windows with rounded corners
- Dragging, resizing, maximize/minimize, Alt+Tab, Alt+F4, Ctrl+Alt+T, start menu, taskbar
- Applications are separate processes and talk to the desktop through shared memory and local sockets; if one crashes, the desktop keeps running
- Terminal (VT100), Files, Text Editor, Image Viewer, PDF Reader, Music (WAV, FLAC), Clock, Screenshot, Settings, System Monitor, Calculator
- Four virtual desktops, window snapping, lock screen, clipboard, drag and drop, notifications (`bildir`)
- `pdf`: PDF reader with its own renderer (transparency, shadings, embedded fonts, JPEG 2000, JBIG2, password-protected files), text selection and search, outline, links, full screen. Extracts text and PNGs from the terminal
- `gui` library: drawing, TrueType text, image decoders (PNG, JPEG, WebP, GIF, SVG, BMP) and widgets

## Build and run

Requirements: `rustup`, `make`, `git`, `xorriso`, `python3`, a C compiler,
`clang`, `lld`, `llvm`, `qemu-system-x86_64`, and OVMF for UEFI.

```sh
# Ubuntu / Debian
sudo apt install make git xorriso mtools gcc clang lld llvm python3 python3-pil qemu-system-x86 ovmf

make run          # run in QEMU with UEFI (window, sound, network)
make run-bios     # run with BIOS
make run-headless # no window, serial output in the terminal
make release      # optimized build (recommended for real hardware)
make unit         # unit tests on the host
make test         # automated tests in QEMU
```

The right Rust nightly is installed through `rust-toolchain.toml`; Limine is
downloaded into `build/` on the first build. The first `make run` creates a
256 MiB FAT32 data disk (`build/disk.img`), which Larp mounts as `/mnt/vda1`.

Variables:

| Variable | Default | Description |
|---|---|---|
| `MEMORY` | `512M` | RAM |
| `CPUS` | `2` | Number of CPUs |
| `AUDIO` | `pa` (`coreaudio` on macOS) | QEMU audio backend: `pa`, `alsa`, `coreaudio`, `dsound`, `none` |
| `HTTP_PORT` | `8080` | Guest port 80 is forwarded to this host port |
| `QEMUFLAGS` | | Extra QEMU options |

For example, run `httpd /home/larp &` in Larp and open `http://localhost:8080/`
in a browser on the host.

## First steps

At boot the text console starts the `lsh` shell as user `larp`. The default
passwords are `larp` (user `larp`) and `larp` (`root`); change them with
`passwd`.

```sh
help                        # list commands
yardim ls                   # manual page of a command
masa                        # back to the desktop from the console (Ctrl+Alt+Backspace to exit)
larpfetch                   # system summary
edit notes.txt              # text editor
ping 10.0.2.2               # network (QEMU gateway)
fetch https://example.com/  # download over HTTPS
gez https://nodejs.org      # browse the web in the text console (h: help)
tarayici https://nodejs.org # graphical browser, on the desktop
play /usr/share/sounds/acilis.wav
keymap us                   # US keyboard layout (default is Turkish Q)
shutdown                    # power off
```

In the live system (booted from USB/ISO, or with `make run` in QEMU) the root
file system is in RAM: changes under `/home/larp` are lost on reboot. For
persistent files, write to a mounted disk (for example `/mnt/vda1` or
`/mnt/sda1`) or install Larp to a disk. In an installed system the root is ext2
and `/home` persists. Details: `/home/larp/BENIOKU.txt`.

## Running on real hardware

1. Build `larp.iso` with `make release`.
2. Write the ISO **raw** to a USB drive:
   - Linux: `sudo dd if=larp.iso of=/dev/sdX bs=4M status=progress && sync`
   - Windows: Rufus (**DD mode**) or balenaEtcher
   - macOS: balenaEtcher
3. Pick the USB drive in the boot menu (usually F12, F11, F8 or Esc).
   With UEFI, **Secure Boot must be off**. Legacy BIOS (CSM) also works.

The ISO on the USB drive is read-only. To store files, plug in a second USB
drive formatted as FAT32 or ext2: it is mounted under `/mnt/`. FAT32 and ext2
partitions on attached disks are also mounted read/write.

### Installing to a disk

```sh
bolum                 # list disks
su -c 'kur sda'       # install to disk sda
```

`kur` **erases everything on the disk** and asks you to type `evet` (yes) to
confirm. It creates a 64 MiB EFI partition, a 1 MiB BIOS boot partition and an
ext2 root partition; the disk must be at least 320 MiB. If partitions of the
target disk are mounted, `umount` them first. `bolum` and `mkfs` also destroy
data; use them with care.

### Hardware support

| Component | Supported | Not supported |
|---|---|---|
| CPU | x86_64, multicore (SMP) | 32-bit |
| Display | UEFI GOP / VESA framebuffer, resolution choice in the Limine menu, 2× scaling on high resolutions | GPU acceleration, changing resolution while running |
| Keyboard/mouse | PS/2, USB HID (xHCI, EHCI, behind hubs) | Very old controllers that are UHCI/OHCI only |
| Storage | SATA (AHCI), NVMe, USB drives, virtio | SATA in IDE mode, RAID mode (Intel RST: select AHCI in BIOS) |
| Network | Intel e1000/e1000e, Realtek RTL8111/8168/8169/8136, virtio-net | Wi-Fi, Broadcom |
| Sound | Intel HD Audio (including HDMI/DP) | USB audio |
| File systems | ext2, FAT32 (read/write) | NTFS, ext4, exFAT |

Realtek RTL8168, Intel I219, HDA jack detection and HDMI,
battery/lid/embedded-controller support and the deep MWAIT sleep states have
not been tried on real hardware: QEMU does not emulate them. If you try them,
the output of `larp-rapor` helps with bug reports.

### Known gaps

- No Wi-Fi yet (see [PLAN.md](PLAN.md)).
- `tarayici` does not support frames, WebGL, WebAssembly,
  audio or video, so many script-heavy sites look incomplete.
- The cryptography and TLS code is specific to this project and has had no
  outside security audit; do not rely on it for sensitive data.

### Troubleshooting

- **No boot / black screen:** turn off Secure Boot; if that does not help, try
  CSM/legacy BIOS mode or another resolution from the Limine menu. If the
  Limine menu appears, the boot loader works.
- **Keyboard does not work:** enable "USB legacy support" in the BIOS or try a
  PS/2 keyboard. For wrong characters use `keymap us` / `keymap tr`.
- **Disk not found:** set the SATA mode to AHCI. Check the detected devices
  with `lsblk` and `lspci`.
- **No sound:** `cat /proc/sound` shows whether a sound card was found. Some
  laptops need vendor-specific speaker setup; try the headphone output.
- **Panic screen:** the message and stack trace show the cause. Read the kernel
  log with `dmesg`; it is also written to the serial port (COM1, 115200 baud).

## Project layout

```
Larp/
├── kernel/src/
│   ├── main.rs           boot sequence
│   ├── arch/x86_64/      GDT, IDT, APIC, interrupts, FPU
│   ├── mm/               physical/virtual memory, heap, swap
│   ├── task/             threads, scheduler
│   ├── proc.rs           processes, address spaces
│   ├── syscall.rs        system calls
│   ├── fs/               VFS, ramfs, ext2, FAT32, devfs, procfs, page cache
│   ├── block/            block layer, cache, partitions
│   ├── net/              ARP, IPv4, IPv6, ICMP, UDP, TCP, DHCP, DNS, sockets
│   ├── aml/              ACPI AML interpreter
│   └── drivers/          console, PS/2, PCI, AHCI, NVMe, virtio, network cards,
│                         USB, HDA sound, PTY, TTY
├── abi/                  definitions shared by kernel and userspace
├── userspace/
│   ├── liblarp/          library for user programs
│   ├── gui/              GUI library
│   ├── libc/             C library
│   ├── ports/            Lua, TinyCC, DOOM
│   ├── c/                programs written in C
│   └── programs/src/bin/ programs (lsh, edit, masa, ...)
├── base/                 files copied into the root file system
├── tools/                disk, sound and image generators, C compiler, tests
├── docs/                 architecture docs, screenshots
├── limine.conf           boot menu
└── Makefile
```

Architecture docs: [memory](docs/memory.md), [scheduler](docs/scheduler.md),
[file system](docs/vfs.md), [network](docs/network.md),
[JavaScript](docs/javascript.md).

## Third-party parts

| Part | Where | License |
|---|---|---|
| [Limine](https://github.com/limine-bootloader/limine) boot loader | downloaded at build time, copied into the ISO and, for `kur`, into the initrd | `LICENSE` in its repository |
| Lua 5.4.7 | [`userspace/ports/lua`](userspace/ports/lua/LARP.md) | MIT ([`LICENSE`](userspace/ports/lua/LICENSE)) |
| TinyCC 0.9.28rc | [`userspace/ports/tcc`](userspace/ports/tcc/LARP.md) | GNU LGPL 2.1 ([`COPYING`](userspace/ports/tcc/COPYING)) |
| Crispy Doom 7.2.0 | [`userspace/ports/doom`](userspace/ports/doom/LARP.md) | GNU GPL 2+ ([`COPYING.md`](userspace/ports/doom/COPYING.md)) |
| [Freedoom](https://freedoom.github.io) 0.13.0 game data | downloaded at build time, copied into the initrd | BSD-3-Clause |
| Instrument Sans font | `base/usr/share/fonts` | SIL OFL 1.1 ([`OFL.txt`](base/usr/share/fonts/OFL.txt)) |
| Liberation fonts | `base/usr/share/fonts` | SIL OFL 1.1 ([`LICENSE-Liberation.txt`](base/usr/share/fonts/LICENSE-Liberation.txt)) |
| DejaVu Sans font | `base/usr/share/fonts` | Bitstream Vera ([`LICENSE-DejaVu.txt`](base/usr/share/fonts/LICENSE-DejaVu.txt)) |
| Adobe Glyph List | `userspace/gui/src/pdf/glifler.txt` | BSD-3-Clause ([`LICENSE-AGL.txt`](base/usr/share/fonts/LICENSE-AGL.txt)) |
| Mozilla root certificates | [`base/etc/ssl/certs.pem`](base/etc/ssl/certs.pem) | MPL 2.0 |

A few Rust crates (`limine`, `spin`, `log`, `x86_64`, `noto-sans-mono-bitmap`,
`libm`) are also downloaded during the build.

## License

Larp is released under the [MIT License](LICENSE). The third-party parts listed
above keep their own licenses.
