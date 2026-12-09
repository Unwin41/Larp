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
INITRD    := $(BUILD)/initrd.tar
INITRD_ROOT := $(BUILD)/initrd_root
# Veri diski (FAT32, virtio-blk olarak bağlanır; ilk çalıştırmada oluşturulur)
DISK      ?= $(BUILD)/disk.img
DISK_FLAGS := -drive file=$(DISK),format=raw,if=virtio

NET_FLAGS   := -netdev user,id=n0,hostfwd=tcp::$(HTTP_PORT)-:80 -device e1000e,netdev=n0
AUDIO_FLAGS = -audiodev $(AUDIO),id=snd0 -device ich9-intel-hda -device hda-output,audiodev=snd0
QEMU_COMMON = -M q35 -cpu max -m $(MEMORY) -smp $(CPUS) -serial stdio -no-reboot -no-shutdown \
	$(NET_FLAGS) $(AUDIO_FLAGS) $(QEMUFLAGS)

.PHONY: all kernel userspace initrd disk iso run run-bios run-headless release test unit clean distclean FORCE

all: iso

kernel:
	cargo build --profile $(PROFILE)

$(KERNEL): kernel

userspace:
	cd $(USER_DIR) && cargo build --release

# initrd: /bin altındaki programlar + base/ içindeki dosyalar (USTAR arşivi).
initrd: userspace
	@rm -rf $(INITRD_ROOT)
	@mkdir -p $(INITRD_ROOT)/bin
	@cp -r base/. $(INITRD_ROOT)/
	@for b in $(USER_BINS); do cp $(USER_OUT)/$$b $(INITRD_ROOT)/bin/$$b; done
	@# İzinler: sistem dosyaları kökün (0644/0755), parolalar yalnızca kökün,
	@# su ve passwd setuid kök, /home/larp kullanıcının (uid 1000).
	@chmod -R u=rwX,go=rX $(INITRD_ROOT)
	@chmod 0755 $(INITRD_ROOT)/bin/*
	@chmod 4755 $(INITRD_ROOT)/bin/su $(INITRD_ROOT)/bin/passwd
	@chmod 0700 $(INITRD_ROOT)/root
	@python3 tools/mkshadow.py root=larp larp=larp > $(INITRD_ROOT)/etc/shadow
	@chmod 0600 $(INITRD_ROOT)/etc/shadow
	@cd $(INITRD_ROOT) && tar --format=ustar --numeric-owner --owner=0 --group=0 --exclude=./home/larp -cf ../initrd.tar . \
		&& tar --format=ustar --numeric-owner --owner=1000 --group=1000 -rf ../initrd.tar ./home/larp
	@echo "→ initrd: $(words $(USER_BINS)) program, $$(du -h $(INITRD) | cut -f1)"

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
	cp $(KERNEL) $(ISO_ROOT)/boot/larp-kernel
	cp $(INITRD) $(ISO_ROOT)/boot/initrd.tar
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

clean:
	cargo clean
	cd $(USER_DIR) && cargo clean
	cd tools/hosttest && cargo clean
	rm -rf $(ISO_ROOT) $(ISO)

distclean: clean
	rm -rf $(BUILD)
