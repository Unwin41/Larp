# Larp derleme sistemi
#
#   make            → kernel + ISO
#   make run        → QEMU, UEFI (OVMF)
#   make run-bios   → QEMU, BIOS (SeaBIOS)
#   make run-headless → pencere yok, seri çıktı terminalde
#   make release    → optimize derleme (PROFILE=release)
#   make disk       → FAT32 veri diski (build/disk.img, virtio-blk)
#   make test       → otomatik testler (QEMU, pencere yok)
#   make unit       → ana makinede birim testleri (QEMU gerekmez)

PROFILE   ?= dev
LIMINE_BRANCH ?= v11.x-binary
QEMU      ?= qemu-system-x86_64
MEMORY    ?= 512M
CPUS      ?= 2
QEMUFLAGS ?=
# Ses arka ucu: pa (PulseAudio/PipeWire), alsa, coreaudio (macOS), dsound (Windows), none
AUDIO     ?= $(if $(filter Darwin,$(shell uname -s)),coreaudio,pa)
# Konuk 80. portu (httpd) ana makinenin bu portuna yönlendirilir.
HTTP_PORT ?= 8080
# Konuk 22. portu (sshd): ssh -p 2222 larp@localhost
SSH_PORT  ?= 2222

# OVMF (UEFI firmware) yolları; dağıtıma göre değişebilir.
OVMF_CODE ?= $(firstword $(wildcard /usr/share/OVMF/OVMF_CODE_4M.fd /usr/share/OVMF/OVMF_CODE.fd /usr/share/edk2/x64/OVMF_CODE.4m.fd /usr/share/edk2/x64/OVMF_CODE.fd /usr/share/edk2-ovmf/x64/OVMF_CODE.fd /usr/share/qemu/edk2-x86_64-code.fd))
OVMF_VARS ?= $(firstword $(wildcard /usr/share/OVMF/OVMF_VARS_4M.fd /usr/share/OVMF/OVMF_VARS.fd /usr/share/edk2/x64/OVMF_VARS.4m.fd /usr/share/edk2/x64/OVMF_VARS.fd /usr/share/edk2-ovmf/x64/OVMF_VARS.fd))

ifeq ($(PROFILE),dev)
  CARGO_PROFILE_DIR := debug
else
  CARGO_PROFILE_DIR := $(PROFILE)
endif

BUILD   := build
KERNEL  := target/x86_64-unknown-none/$(CARGO_PROFILE_DIR)/kernel
ISO     := larp.iso
LIMINE  := $(BUILD)/limine
ISO_ROOT := $(BUILD)/iso_root

# Kullanıcı programları (userspace/ çalışma alanı, her zaman optimize derlenir)
USER_DIR  := userspace
USER_OUT  := $(USER_DIR)/target/x86_64-larp/release
USER_BINS := $(sort $(basename $(notdir $(wildcard $(USER_DIR)/programs/src/bin/*.rs))) $(notdir $(patsubst %/,%,$(dir $(wildcard $(USER_DIR)/programs/src/bin/*/main.rs)))))
# C kütüphanesi (Rust staticlib + csrc/ altındaki C kodu) ve C programları
LIBC_DIR  := $(USER_DIR)/libc
LIBC_OUT  := $(BUILD)/libc
LIBC_A    := $(LIBC_OUT)/libc.a
LIBC_SRC  := $(wildcard $(LIBC_DIR)/csrc/*.c) $(wildcard $(LIBC_DIR)/csrc/*.S)
LIBC_OBJS := $(patsubst $(LIBC_DIR)/csrc/%,$(LIBC_OUT)/%.o,$(LIBC_SRC))
LIBC_HDRS := $(wildcard $(LIBC_DIR)/include/*.h $(LIBC_DIR)/include/sys/*.h $(LIBC_DIR)/include/larp/*.h $(LIBC_DIR)/csrc/*.h)
CLANG_RES  = $(shell clang -print-resource-dir)
LIBC_CFLAGS = --target=x86_64-unknown-none-elf -fPIE -fno-stack-protector -fno-plt -ffreestanding \
	-nostdinc -isystem $(LIBC_DIR)/include -isystem $(CLANG_RES)/include \
	-O2 -std=gnu11 -Wall -Wextra -Wno-unused-parameter -Wno-sign-compare
C_DIR     := $(USER_DIR)/c
C_BINS    := $(basename $(notdir $(wildcard $(C_DIR)/*.c)))
PORT_NAMES := lua luac tcc limine doom doom-ayar
PORT_BINS  = $(addprefix $(BUILD)/ports/bin/,$(PORT_NAMES))
INITRD    := $(BUILD)/initrd.tar
INITRD_ROOT := $(BUILD)/initrd_root
# Veri diski (FAT32, virtio-blk olarak bağlanır; ilk çalıştırmada oluşturulur)
DISK      ?= $(BUILD)/disk.img
DISK_FLAGS := -drive file=$(DISK),format=raw,if=virtio

NET_FLAGS   := -netdev user,id=n0,hostfwd=tcp::$(HTTP_PORT)-:80,hostfwd=tcp:127.0.0.1:$(SSH_PORT)-:22 -device e1000e,netdev=n0
AUDIO_FLAGS = -audiodev $(AUDIO),id=snd0 -device ich9-intel-hda -device hda-output,audiodev=snd0
QEMU_COMMON = -M q35 -cpu max -m $(MEMORY) -smp $(CPUS) -serial stdio -no-reboot -no-shutdown \
	$(NET_FLAGS) $(AUDIO_FLAGS) $(QEMUFLAGS)

.PHONY: all kernel userspace libc cprogs initrd disk iso run run-bios run-headless release test unit clean distclean FORCE

all: iso

kernel:
	cargo build --profile $(PROFILE)

$(KERNEL): kernel

userspace:
	cd $(USER_DIR) && cargo build --release

$(LIBC_OUT)/%.o: $(LIBC_DIR)/csrc/% $(LIBC_HDRS)
	@mkdir -p $(LIBC_OUT)
	clang $(LIBC_CFLAGS) -c $< -o $@

# libc.a = Rust tarafı (liblarpc.a: liblarp, core, compiler_builtins dahil) + C nesneleri
$(LIBC_A): userspace $(LIBC_OBJS)
	@cp $(USER_OUT)/liblarpc.a $@.tmp
	@llvm-ar rcs $@.tmp $(LIBC_OBJS)
	@mv $@.tmp $@

libc: $(LIBC_A)

$(LIBC_OUT)/bin/%: $(C_DIR)/%.c $(LIBC_A) $(LIBC_HDRS) tools/larp-cc
	@mkdir -p $(LIBC_OUT)/bin
	tools/larp-cc -O2 -Wall -Wextra -o $@ $<

cprogs: $(addprefix $(LIBC_OUT)/bin/,$(C_BINS)) $(PORT_BINS)

# ───────────── Taşınan C programları (userspace/ports) ─────────────
PORTS_OUT := $(BUILD)/ports
PORT_CFLAGS := -O2 -w

# Lua 5.4: lua (yorumlayıcı) ve luac (derleyici)
LUA_DIR  := $(USER_DIR)/ports/lua
LUA_CORE := $(filter-out $(LUA_DIR)/lua.c $(LUA_DIR)/luac.c,$(wildcard $(LUA_DIR)/*.c))
LUA_OBJS := $(patsubst $(LUA_DIR)/%.c,$(PORTS_OUT)/lua/%.o,$(LUA_CORE))

$(PORTS_OUT)/lua/%.o: $(LUA_DIR)/%.c $(wildcard $(LUA_DIR)/*.h) $(LIBC_HDRS)
	@mkdir -p $(PORTS_OUT)/lua
	@tools/larp-cc $(PORT_CFLAGS) -DLUA_USE_POSIX -c -o $@ $<

$(PORTS_OUT)/bin/lua: $(LUA_OBJS) $(PORTS_OUT)/lua/lua.o $(LIBC_A)
	@mkdir -p $(PORTS_OUT)/bin
	tools/larp-cc -o $@ $(PORTS_OUT)/lua/lua.o $(LUA_OBJS)

$(PORTS_OUT)/bin/luac: $(LUA_OBJS) $(PORTS_OUT)/lua/luac.o $(LIBC_A)
	@mkdir -p $(PORTS_OUT)/bin
	tools/larp-cc -o $@ $(PORTS_OUT)/lua/luac.o $(LUA_OBJS)

# Limine'nin kurulum aracı (kur, BIOS önyükleme kodunu diske yazar)
$(PORTS_OUT)/bin/limine: $(LIMINE)/BOOTX64.EFI $(LIBC_A)
	@mkdir -p $(PORTS_OUT)/bin
	tools/larp-cc -O2 -std=c99 -w -o $@ $(LIMINE)/limine.c

# TinyCC: Larp üzerinde C derleyicisi (tek kaynak dosyası olarak derlenir)
TCC_DIR  := $(USER_DIR)/ports/tcc
TCC_LIB_SRC := libtcc1.c va_list.c builtin.c stdatomic.c dsohandle.c alloca.S alloca-bt.S atomic.S
TCC_LIB_OBJS := $(addprefix $(PORTS_OUT)/tcc/,$(addsuffix .o,$(TCC_LIB_SRC)))
TCC_CRT := $(addprefix $(PORTS_OUT)/tcc/,crt1.o crti.o crtn.o)
TCC_RUNMAIN := $(PORTS_OUT)/tcc/runmain.o

$(PORTS_OUT)/bin/tcc: $(wildcard $(TCC_DIR)/*.c $(TCC_DIR)/*.h $(TCC_DIR)/larp/*.h) $(LIBC_A) $(PORTS_OUT)/tcc/libtcc1.a $(TCC_CRT) $(TCC_RUNMAIN)
	@mkdir -p $(PORTS_OUT)/bin
	tools/larp-cc $(PORT_CFLAGS) -DONE_SOURCE=1 -I$(TCC_DIR)/larp -I$(TCC_DIR) -o $@ $(TCC_DIR)/tcc.c

$(PORTS_OUT)/tcc/%.o: $(TCC_DIR)/lib/% $(LIBC_HDRS)
	@mkdir -p $(PORTS_OUT)/tcc
	@tools/larp-cc -O2 -w -fno-omit-frame-pointer -I$(TCC_DIR) -c -o $@ $<

$(PORTS_OUT)/tcc/libtcc1.a: $(TCC_LIB_OBJS)
	@rm -f $@ && llvm-ar rcs $@ $^

$(TCC_RUNMAIN): $(TCC_DIR)/lib/runmain.c $(LIBC_HDRS)
	@mkdir -p $(PORTS_OUT)/tcc
	@tools/larp-cc -O2 -w -c -o $@ $<

$(PORTS_OUT)/tcc/crt1.o: $(TCC_DIR)/larp/crt1.c
	@mkdir -p $(PORTS_OUT)/tcc
	@tools/larp-cc -O2 -c -o $@ $<

$(PORTS_OUT)/tcc/crti.o $(PORTS_OUT)/tcc/crtn.o: $(TCC_DIR)/larp/empty.c
	@mkdir -p $(PORTS_OUT)/tcc
	@tools/larp-cc -O2 -c -o $@ $<

# DOOM: Crispy Doom (oyun ve ayar aracı) + Freedoom'un özgür içeriği.
# SDL yerine larp/SDL.h, o da libc'nin <larp/pencere.h>'si üzerinde çalışır.
DOOM_DIR  := $(USER_DIR)/ports/doom
DOOM_OUT  := $(PORTS_OUT)/doom
DOOM_HDRS := $(shell find $(DOOM_DIR) -name '*.h')
DOOM_CFLAGS := $(PORT_CFLAGS) -fwrapv -Werror=implicit-function-declaration -DLARP_PORT -I$(DOOM_DIR)/larp -I$(DOOM_DIR)/src -I$(DOOM_DIR)/src/doom -I$(DOOM_DIR)/opl -I$(DOOM_DIR)/textscreen
DOOM_SRC  := $(wildcard $(addprefix $(DOOM_DIR)/,src/*.c src/doom/*.c opl/*.c textscreen/*.c larp/*.c))
# Ayar aracı oyunun yalnızca ortak kısımlarını kullanır (z_native: basit bellek ayırıcı).
DOOM_SETUP_SRC := $(wildcard $(addprefix $(DOOM_DIR)/,src/setup/*.c textscreen/*.c)) $(addprefix $(DOOM_DIR)/,larp/larp_sdl.c larp/larp_msgbox.c \
	$(addprefix src/,$(addsuffix .c,aes_prng crispy d_iwad d_mode deh_str i_system i_timer m_argv m_config m_controls m_fixed m_misc \
	net_common net_io net_packet net_petname net_query net_sdl net_structrw z_native)))
DOOM_OBJS := $(patsubst $(DOOM_DIR)/%.c,$(DOOM_OUT)/%.o,$(filter-out %/z_native.c,$(DOOM_SRC)))
DOOM_SETUP_OBJS := $(patsubst $(DOOM_DIR)/%.c,$(DOOM_OUT)/%.o,$(DOOM_SETUP_SRC))

$(DOOM_OUT)/%.o: $(DOOM_DIR)/%.c $(DOOM_HDRS) $(LIBC_HDRS)
	@mkdir -p $(dir $@)
	@tools/larp-cc $(DOOM_CFLAGS) -c -o $@ $<

$(PORTS_OUT)/bin/doom: $(DOOM_OBJS) $(LIBC_A)
	@mkdir -p $(PORTS_OUT)/bin
	tools/larp-cc -o $@ $(DOOM_OBJS)

$(DOOM_OUT)/ayar_main.o: $(DOOM_DIR)/src/i_main.c $(DOOM_HDRS) $(LIBC_HDRS)
	@mkdir -p $(dir $@)
	@tools/larp-cc $(DOOM_CFLAGS) -DLARP_SETUP -c -o $@ $<

$(PORTS_OUT)/bin/doom-ayar: $(DOOM_SETUP_OBJS) $(DOOM_OUT)/ayar_main.o $(LIBC_A)
	@mkdir -p $(PORTS_OUT)/bin
	tools/larp-cc -o $@ $(DOOM_SETUP_OBJS) $(DOOM_OUT)/ayar_main.o

# Freedoom (BSD): iki oyun dosyası gzip ile küçültülür; oyun açarken çözer.
FREEDOOM_VERSION := 0.13.0
FREEDOOM_SHA256  := 3f9b264f3e3ce503b4fb7f6bdcb1f419d93c7b546f4df3e874dd878db9688f59
FREEDOOM         := $(BUILD)/freedoom

$(FREEDOOM)/hazir-$(FREEDOOM_VERSION):
	@rm -rf $(FREEDOOM) && mkdir -p $(FREEDOOM)
	curl -fL --retry 4 -o $(FREEDOOM)/freedoom.zip https://github.com/freedoom/freedoom/releases/download/v$(FREEDOOM_VERSION)/freedoom-$(FREEDOOM_VERSION).zip
	echo "$(FREEDOOM_SHA256)  $(FREEDOOM)/freedoom.zip" | sha256sum -c -
	python3 -I tools/freedoom.py $(FREEDOOM)/freedoom.zip $(FREEDOOM)
	@touch $@

# initrd: /bin altındaki programlar + base/ içindeki dosyalar (USTAR arşivi).
initrd: userspace cprogs $(LIMINE)/BOOTX64.EFI $(FREEDOOM)/hazir-$(FREEDOOM_VERSION)
	@rm -rf $(INITRD_ROOT)
	@mkdir -p $(INITRD_ROOT)/bin $(INITRD_ROOT)/usr/lib $(INITRD_ROOT)/usr/share/larp
	@cp -r base/. $(INITRD_ROOT)/
	@for b in $(USER_BINS); do cp $(USER_OUT)/$$b $(INITRD_ROOT)/bin/$$b; done
	@for b in $(C_BINS); do cp $(LIBC_OUT)/bin/$$b $(INITRD_ROOT)/bin/$$b; done
	@for b in $(PORT_NAMES); do cp $(BUILD)/ports/bin/$$b $(INITRD_ROOT)/bin/$$b; done
	@# C geliştirme dosyaları: başlıklar ve libc.a
	@cp -r $(LIBC_DIR)/include $(INITRD_ROOT)/usr/include
	@cp $(LIBC_A) $(INITRD_ROOT)/usr/lib/libc.a
	@cp $(TCC_CRT) $(INITRD_ROOT)/usr/lib/
	@mkdir -p $(INITRD_ROOT)/usr/lib/tcc
	@cp -r $(TCC_DIR)/include $(INITRD_ROOT)/usr/lib/tcc/include
	@cp $(PORTS_OUT)/tcc/libtcc1.a $(TCC_RUNMAIN) $(INITRD_ROOT)/usr/lib/tcc/
	@# Kurulum (kur) için önyükleyici dosyaları
	@cp $(LIMINE)/BOOTX64.EFI $(LIMINE)/limine-bios.sys $(INITRD_ROOT)/usr/share/larp/
	@cp $(LIMINE)/LICENSE $(INITRD_ROOT)/usr/share/larp/LIMINE-LISANS
	@# DOOM: oyun içeriği ve lisanslar
	@mkdir -p $(INITRD_ROOT)/usr/share/games/doom
	@cp $(FREEDOOM)/*.wad $(FREEDOOM)/*.txt $(INITRD_ROOT)/usr/share/games/doom/
	@cp $(DOOM_DIR)/COPYING.md $(INITRD_ROOT)/usr/share/games/doom/DOOM-LISANS
	@ln -sf mkfs $(INITRD_ROOT)/bin/mkfs.ext2 && ln -sf mkfs $(INITRD_ROOT)/bin/mkfs.fat
	@ln -sf gzip $(INITRD_ROOT)/bin/gunzip && ln -sf gzip $(INITRD_ROOT)/bin/zcat
	@ln -sf git $(INITRD_ROOT)/bin/git-upload-pack && ln -sf git $(INITRD_ROOT)/bin/git-receive-pack
	@# İzinler: sistem dosyaları kökün (0644/0755), parolalar yalnızca kökün,
	@# su, passwd, kilitac ve sistemayar setuid kök, /home/larp kullanıcının (uid 1000).
	@chmod -R u=rwX,go=rX $(INITRD_ROOT)
	@find $(INITRD_ROOT)/bin -type f -exec chmod 0755 {} +
	@chmod 4755 $(INITRD_ROOT)/bin/su $(INITRD_ROOT)/bin/passwd $(INITRD_ROOT)/bin/kilitac $(INITRD_ROOT)/bin/sistemayar
	@chmod 0700 $(INITRD_ROOT)/root
	@python3 tools/mkshadow.py root=larp larp=larp > $(INITRD_ROOT)/etc/shadow
	@chmod 0600 $(INITRD_ROOT)/etc/shadow
	@cd $(INITRD_ROOT) && tar --format=ustar --numeric-owner --owner=0 --group=0 --exclude=./home/larp --exclude=./usr/share/games --exclude='./bin/doom*' -cf ../initrd.tar . \
		&& tar --format=ustar --numeric-owner --owner=1000 --group=1000 -rf ../initrd.tar ./home/larp
	@# DOOM ayrı arşivde: az bellekli makinede menüden oyunsuz açılabilsin.
	@# Çekirdek bütün .tar modüllerini açar.
	@cd $(INITRD_ROOT) && tar --format=ustar --numeric-owner --owner=0 --group=0 -cf ../doom.tar ./usr/share/games ./bin/doom ./bin/doom-ayar
	@echo "→ initrd: $(words $(USER_BINS)) Rust + $(words $(C_BINS) $(PORT_NAMES)) C programı, $$(du -h $(INITRD) | cut -f1)"

release:
	$(MAKE) PROFILE=release iso

$(LIMINE)/BOOTX64.EFI:
	@mkdir -p $(BUILD)
	git clone --depth=1 --branch=$(LIMINE_BRANCH) https://github.com/limine-bootloader/limine.git $(LIMINE)

# Limine'nin `bios-install` aracı (USB'den BIOS ile açılış için ISO'ya MBR yazar).
$(LIMINE)/limine: $(LIMINE)/BOOTX64.EFI
	$(CC) -O2 -std=c99 $(LIMINE)/limine.c -o $@

iso: kernel initrd $(LIMINE)/limine
	@rm -rf $(ISO_ROOT)
	@mkdir -p $(ISO_ROOT)/boot/limine $(ISO_ROOT)/EFI/BOOT
	@# Hata ayıklama bölümleri (~9 MB) önyükleyicide boşuna bellek tutar; .symtab kalır (geri izleme).
	llvm-objcopy --strip-debug $(KERNEL) $(ISO_ROOT)/boot/larp-kernel
	cp $(INITRD) $(BUILD)/doom.tar $(ISO_ROOT)/boot/
	cp limine.conf $(ISO_ROOT)/boot/limine/limine.conf
	cp $(LIMINE)/limine-bios.sys $(LIMINE)/limine-bios-cd.bin $(LIMINE)/limine-uefi-cd.bin $(ISO_ROOT)/boot/limine/
	cp $(LIMINE)/BOOTX64.EFI $(LIMINE)/BOOTIA32.EFI $(ISO_ROOT)/EFI/BOOT/
	xorriso -as mkisofs -R -r -J -V LARP \
		-b boot/limine/limine-bios-cd.bin -no-emul-boot -boot-load-size 4 -boot-info-table \
		-hfsplus -apm-block-size 2048 \
		--efi-boot boot/limine/limine-uefi-cd.bin -efi-boot-part --efi-boot-image \
		--protective-msdos-label $(ISO_ROOT) -o $(ISO) 2>/dev/null
	$(LIMINE)/limine bios-install $(ISO) 2>/dev/null
	@echo "→ $(ISO) hazır"

$(DISK):
	@mkdir -p $(BUILD)
	python3 tools/mkdisk.py $@ 256

disk: $(DISK)

$(BUILD)/ovmf_vars.fd:
	@mkdir -p $(BUILD)
	cp $(OVMF_VARS) $@

run: iso $(BUILD)/ovmf_vars.fd $(DISK)
	$(QEMU) $(QEMU_COMMON) $(DISK_FLAGS) \
		-drive if=pflash,unit=0,format=raw,file=$(OVMF_CODE),readonly=on \
		-drive if=pflash,unit=1,format=raw,file=$(BUILD)/ovmf_vars.fd \
		-cdrom $(ISO)

run-bios: iso $(DISK)
	$(QEMU) $(QEMU_COMMON) $(DISK_FLAGS) -cdrom $(ISO)

run-headless: AUDIO = none
run-headless: iso $(BUILD)/ovmf_vars.fd $(DISK)
	$(QEMU) $(QEMU_COMMON) $(DISK_FLAGS) -display none \
		-drive if=pflash,unit=0,format=raw,file=$(OVMF_CODE),readonly=on \
		-drive if=pflash,unit=1,format=raw,file=$(BUILD)/ovmf_vars.fd \
		-cdrom $(ISO)

# Otomatik testler: QEMU pencere olmadan açılır, senaryolar seri porttan koşulur.
# TESTFLAGS ör.: --bios, --only ağ,ses, --keep build/test, --smp 4
test: iso
	python3 tools/test.py $(ISO) $(TESTFLAGS)

# Birim testleri: çekirdek ve liblarp'ın saf modülleri ana makinede derlenir.
HOST_TRIPLE := $(shell rustc -vV 2>/dev/null | sed -n 's/^host: //p')
unit:
	cd tools/hosttest && cargo test --target $(HOST_TRIPLE)
	cd tools/hosttest && cargo build --release --target $(HOST_TRIPLE) --bin gitlarp
	python3 tools/gittest.py

clean:
	cargo clean
	cd $(USER_DIR) && cargo clean
	cd tools/hosttest && cargo clean
	rm -rf $(ISO_ROOT) $(ISO)

distclean: clean
	rm -rf $(BUILD)
