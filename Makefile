KERNEL = target/x86_64-unknown-none/release/kernel
KERNEL_GDB= target/x86_64-unknown-none/debug/kernel
ISO = serix.iso
ISO_GDB = serix-gdb.iso
ISO_ROOT = iso_root
ISO_ROOT_GDB = iso_root_gdb
QEMU_ISO ?= $(ISO)
LIMINE_DIR = limine

# Optional partition test fixture for make gptdisk.
GPT_IMG = gpt.img
DATA_IMG ?= data.img

LIMINE_BRANCH = v10.x-binary
LIMINE_URL = https://github.com/limine-bootloader/limine.git

.PHONY: all run run-host run-gdb run-nographic iso disk gptdisk payload clean limine kernel kernel-gdb ext4d ext4disk policyd init rsh

EXT4D_BIN = target/x86_64-unknown-none/release/ext4d
INIT_BIN = target/x86_64-unknown-none/release/examples/init
# External shell checkout and its independent Cargo target directory.
RSH_URL ?= https://github.com/gitcomit8/rsh.git
RSH_BUILD_DIR ?= $(CURDIR)/target/build
RSH_DIR = $(abspath $(RSH_BUILD_DIR))/rsh
RSH_TARGET_DIR = $(abspath $(RSH_BUILD_DIR))/rsh-target
RSH_DEFAULT_BIN = $(RSH_TARGET_DIR)/x86_64-unknown-none/release/rsh
RSH_BIN ?= $(RSH_DEFAULT_BIN)

# Payload image (docs/USERLAND.md §3): partition 1 is a bootstrap volume the
# kernel can read before ext4d exists, partition 2 is the ext4 userland that
# init mounts read-only. Both are built with mke2fs -d, so no loop device or
# root is needed to populate them.
PAYLOAD_IMG = payload.img
PAYLOAD_STAGE = payload/stage
PAYLOAD_SECTORS = 196608
PAYLOAD_BOOT_START = 2048
PAYLOAD_BOOT_SECTORS = 32768
PAYLOAD_ROOT_START = 34816
PAYLOAD_ROOT_SECTORS = 159744

all: iso

ext4d:
	RUSTFLAGS="-C relocation-model=static" \
	  cargo build -Zbuild-std=core,alloc,compiler_builtins -Zbuild-std-features=compiler-builtins-mem -p ext4d --release --target x86_64-unknown-none

policyd:
	RUSTFLAGS="-C relocation-model=static" \
	  cargo build -Zbuild-std=core,alloc,compiler_builtins -Zbuild-std-features=compiler-builtins-mem -p policyd --release --target x86_64-unknown-none

kernel:
	cargo build -Zbuild-std=core,alloc,compiler_builtins -Zbuild-std-features=compiler-builtins-mem --manifest-path kernel/Cargo.toml --release --target x86_64-unknown-none

kernel-gdb:
	cargo build -Zbuild-std=core,alloc,compiler_builtins -Zbuild-std-features=compiler-builtins-mem --manifest-path kernel/Cargo.toml --target x86_64-unknown-none

limine:
	if [ ! -d $(LIMINE_DIR) ]; then \
		git clone $(LIMINE_URL) --branch=$(LIMINE_BRANCH) --depth=1 $(LIMINE_DIR); \
	fi
	make -C $(LIMINE_DIR)

$(ISO_ROOT)/boot:
	mkdir -p $@

$(ISO_ROOT)/boot/kernel: kernel | $(ISO_ROOT)/boot
	cp $(KERNEL) $@

$(ISO_ROOT_GDB)/boot:
	mkdir -p $@

$(ISO_ROOT_GDB)/boot/kernel: kernel-gdb | $(ISO_ROOT_GDB)/boot
	cp $(KERNEL_GDB) $@

$(ISO_ROOT_GDB)/boot/limine-bios.sys $(ISO_ROOT_GDB)/boot/limine-bios-cd.bin $(ISO_ROOT_GDB)/boot/limine-uefi-cd.bin: limine | $(ISO_ROOT_GDB)/boot
	cp $(LIMINE_DIR)/limine-bios.sys $(ISO_ROOT_GDB)/boot/
	cp $(LIMINE_DIR)/limine-bios-cd.bin $(ISO_ROOT_GDB)/boot/
	cp $(LIMINE_DIR)/limine-uefi-cd.bin $(ISO_ROOT_GDB)/boot/

$(ISO_ROOT_GDB)/limine.conf: ./limine.conf | $(ISO_ROOT_GDB)
	sed 's/^\([[:space:]]*protocol:[[:space:]]*limine\)$$/\1\n    kaslr: no/' $< > $@

$(ISO_ROOT_GDB):
	mkdir -p $@
ext4disk:
	@if [ ! -f ext4.img ]; then \
		dd if=/dev/zero of=ext4.img bs=1M count=128 2>/dev/null; \
		mkfs.ext4 -O ^has_journal,^64bit,^metadata_csum,^dir_index ext4.img; \
		echo "Formatted ext4.img"; \
	else \
		echo "ext4.img exists, skipping"; \
	fi

$(ISO_ROOT)/boot/limine-bios.sys $(ISO_ROOT)/boot/limine-bios-cd.bin $(ISO_ROOT)/boot/limine-uefi-cd.bin: limine | $(ISO_ROOT)/boot
	cp $(LIMINE_DIR)/limine-bios.sys $(ISO_ROOT)/boot/
	cp $(LIMINE_DIR)/limine-bios-cd.bin $(ISO_ROOT)/boot/
	cp $(LIMINE_DIR)/limine-uefi-cd.bin $(ISO_ROOT)/boot/

$(ISO_ROOT)/limine.conf: limine.conf | $(ISO_ROOT)/boot
	cp ./limine.conf $@

CLIENT_FLAGS = --cfg getrandom_backend=\"rdrand\" --cfg aes_backend=\"soft\" \
	--cfg sha2_backend=\"soft\" --cfg curve25519_dalek_backend=\"serial\" \
	--cfg chacha20_force_soft --cfg poly1305_backend=\"soft\" \
	--cfg aes_force_soft --cfg polyval_force_soft --cfg sha2_force_soft

ifdef SERIX_ACCOUNTS
ACCOUNT_FEATURES = --features accounts
ACCOUNT_FLAGS = --cfg sha2_force_soft
endif

init:
	RUSTFLAGS="$(ACCOUNT_FLAGS) -C relocation-model=static -C link-arg=-Tuser.ld -C link-arg=-no-pie" \
	  cargo build -Zbuild-std=core,alloc,compiler_builtins -Zbuild-std-features=compiler-builtins-mem \
	    -p ulib $(ACCOUNT_FEATURES) \
	    --example init --example rsh --example coreutils --example volumetest \
	    --example portability --example edit \
	    --release \
	    --target x86_64-unknown-none

ifdef SERIX_ACCOUNTS
	RUSTFLAGS="$(CLIENT_FLAGS) -C relocation-model=static -C link-arg=-Tuser.ld -C link-arg=-no-pie" \
	  cargo build -Zbuild-std=core,alloc,compiler_builtins -Zbuild-std-features=compiler-builtins-mem \
	    -p netclient --example session --release --target x86_64-unknown-none
endif
ifdef SERIX_TEST_IP
	RUSTFLAGS="$(CLIENT_FLAGS) -C relocation-model=static -C link-arg=-Tuser.ld -C link-arg=-no-pie" \
	  cargo build -Zbuild-std=core,alloc,compiler_builtins -Zbuild-std-features=compiler-builtins-mem \
	    -p netclient --example netcheck --release --target x86_64-unknown-none
endif

# Refresh main on every payload build. The adjacent symlink lets rsh use the
# ulib sources from this exact Serix checkout without fetching another kernel.
rsh:
ifeq ($(abspath $(RSH_BIN)),$(RSH_DEFAULT_BIN))
	mkdir -p "$(abspath $(RSH_BUILD_DIR))"
	@if [ ! -e "$(abspath $(RSH_BUILD_DIR))/serix" ]; then \
		ln -s "$(CURDIR)" "$(abspath $(RSH_BUILD_DIR))/serix"; \
	fi
	@test "$$(realpath "$(abspath $(RSH_BUILD_DIR))/serix")" = "$$(realpath "$(CURDIR)")" || \
		{ echo "rsh build directory points to a different Serix checkout" >&2; exit 1; }
	@if [ ! -d "$(RSH_DIR)/.git" ]; then \
		git clone --single-branch --branch main "$(RSH_URL)" "$(RSH_DIR)"; \
	fi
	@test "$$(git -C "$(RSH_DIR)" remote get-url origin)" = "$(RSH_URL)" || \
		{ echo "rsh checkout has a different origin; select another RSH_BUILD_DIR" >&2; exit 1; }
	@test "$$(git -C "$(RSH_DIR)" branch --show-current)" = main || \
		{ echo "rsh checkout must be on main" >&2; exit 1; }
	@test -z "$$(git -C "$(RSH_DIR)" status --porcelain)" || \
		{ echo "rsh checkout has local changes; use a clean RSH_BUILD_DIR" >&2; exit 1; }
	git -C "$(RSH_DIR)" fetch origin main
	git -C "$(RSH_DIR)" merge --ff-only origin/main
	@test "$$(git -C "$(RSH_DIR)" rev-parse HEAD)" = "$$(git -C "$(RSH_DIR)" rev-parse origin/main)" || \
		{ echo "rsh checkout does not match origin/main" >&2; exit 1; }
	@echo "Building rsh at $$(git -C "$(RSH_DIR)" rev-parse HEAD)"
	cd "$(RSH_DIR)" && CARGO_TARGET_DIR="$(RSH_TARGET_DIR)" cargo build --release --locked
else
	@test -f "$(RSH_BIN)" || { echo "RSH_BIN does not exist: $(RSH_BIN)" >&2; exit 1; }
endif

$(ISO_ROOT)/boot/payload.img $(ISO_ROOT_GDB)/boot/payload.img: payload
	mkdir -p $(@D)
	cp --sparse=always $(PAYLOAD_IMG) $@

$(ISO_ROOT)/EFI/BOOT/BOOTX64.EFI $(ISO_ROOT_GDB)/EFI/BOOT/BOOTX64.EFI: limine
	mkdir -p $(@D)
	cp $(LIMINE_DIR)/BOOTX64.EFI $@

define pack_iso
	xorriso -as mkisofs -b boot/limine-bios-cd.bin \
	  -no-emul-boot -boot-load-size 4 -boot-info-table \
	  --efi-boot boot/limine-uefi-cd.bin \
	  -efi-boot-part --efi-boot-image --protective-msdos-label \
	  $(1) -o $(2)
	./limine/limine bios-install $(2)
endef

.PHONY: pack-test-iso
pack-test-iso:
	$(call pack_iso,$(TEST_STAGE),$(TEST_ISO))

iso: $(ISO_ROOT)/EFI/BOOT/BOOTX64.EFI $(ISO_ROOT)/boot/payload.img $(ISO_ROOT)/boot/kernel $(ISO_ROOT)/boot/limine-bios.sys $(ISO_ROOT)/boot/limine-bios-cd.bin $(ISO_ROOT)/boot/limine-uefi-cd.bin $(ISO_ROOT)/limine.conf
	$(call pack_iso,$(ISO_ROOT),$(ISO))

$(ISO_GDB): $(ISO_ROOT_GDB)/EFI/BOOT/BOOTX64.EFI $(ISO_ROOT_GDB)/boot/payload.img $(ISO_ROOT_GDB)/boot/kernel $(ISO_ROOT_GDB)/boot/limine-bios.sys $(ISO_ROOT_GDB)/boot/limine-bios-cd.bin $(ISO_ROOT_GDB)/boot/limine-uefi-cd.bin $(ISO_ROOT_GDB)/limine.conf
	$(call pack_iso,$(ISO_ROOT_GDB),$@)

disk:
	@if [ ! -f disk.img ] || [ "$$(file disk.img | grep -c ext2)" -eq 0 ]; then \
		dd if=/dev/zero of=disk.img bs=1M count=64 2>/dev/null; \
		mkfs.ext2 -O ^resize_inode disk.img; \
		echo "Formatted disk.img as ext2"; \
	else \
		echo "disk.img already ext2, skipping format"; \
	fi

# Keep the persistent data disk separate from the legacy ext2 test image.
.PHONY: data
data:
	@if [ ! -e "$(DATA_IMG)" ]; then \
		set -e; tmp="$(DATA_IMG).tmp"; stage=$$(mktemp -d); \
		trap 'rm -rf "$$stage"' EXIT; \
		for path in home/ayaan home/bin/ayaan home/config/ayaan home/cache/ayaan home/data/ayaan tmp; do mkdir -p "$$stage/$$path"; done; \
		truncate -s 64M "$$tmp"; \
		printf 'label: gpt\nstart=2048, size=126976, type=linux, name="serix-data"\n' | sfdisk --quiet "$$tmp"; \
		mke2fs -q -F -t ext4 -b 1024 -O ^has_journal,^64bit,^metadata_csum,^dir_index \
		  -E offset=1048576 -d "$$stage" "$$tmp" 62464; \
		printf SERIXTX1 | dd of="$$tmp" bs=512 seek=2048 conv=notrunc status=none; \
		mv "$$tmp" "$(DATA_IMG)"; \
	fi

gptdisk:
	@if [ ! -f $(GPT_IMG) ]; then \
		dd if=/dev/zero of=$(GPT_IMG) bs=1M count=64 2>/dev/null; \
		printf 'label: gpt\nstart=2048, size=16384, type=0FC63DAF-8483-4772-8E79-3D69D8477DE4, name="serix-boot"\nstart=18432, size=110592, type=0FC63DAF-8483-4772-8E79-3D69D8477DE4, name="serix-root"\n' \
			| sfdisk --quiet $(GPT_IMG); \
		echo "Created $(GPT_IMG) (GPT, 2 partitions)"; \
	else \
		echo "$(GPT_IMG) exists, skipping"; \
	fi

payload: ext4d policyd init rsh
	rm -rf $(PAYLOAD_STAGE)
	mkdir -p $(PAYLOAD_STAGE)/boot/system/services \
	         $(PAYLOAD_STAGE)/root/system/services $(PAYLOAD_STAGE)/root/mnt $(PAYLOAD_STAGE)/root/bin \
	         $(PAYLOAD_STAGE)/root/usr/bin $(PAYLOAD_STAGE)/root/ubin \
	         $(PAYLOAD_STAGE)/root/system/bin $(PAYLOAD_STAGE)/root/etc/serix \
	         $(PAYLOAD_STAGE)/root/tmp $(PAYLOAD_STAGE)/root/home $(PAYLOAD_STAGE)/root/ramfs
	cp payload/bootstrap/SERIX.MRK $(PAYLOAD_STAGE)/boot/
	cp $(EXT4D_BIN) $(PAYLOAD_STAGE)/boot/system/services/ext4d
	cp $(INIT_BIN) $(PAYLOAD_STAGE)/boot/system/services/init
	cp target/x86_64-unknown-none/release/policyd $(PAYLOAD_STAGE)/root/system/services/policyd
	cp "$(RSH_BIN)" $(PAYLOAD_STAGE)/root/usr/bin/rsh
	cp target/x86_64-unknown-none/release/examples/volumetest $(PAYLOAD_STAGE)/root/ubin/selftest
	cp target/x86_64-unknown-none/release/examples/edit $(PAYLOAD_STAGE)/root/ubin/edit
ifdef SERIX_ACCOUNTS
	strip -o $(PAYLOAD_STAGE)/root/system/services/session target/x86_64-unknown-none/release/examples/session
	cp "$(SERIX_ACCOUNTS)" $(PAYLOAD_STAGE)/root/etc/serix/accounts
ifdef SERIX_ACCOUNT_CA
	cp "$(SERIX_ACCOUNT_CA)" $(PAYLOAD_STAGE)/root/etc/serix/ca.der
endif
endif
ifdef SERIX_TEST_IP
	strip -o $(PAYLOAD_STAGE)/root/system/services/netcheck target/x86_64-unknown-none/release/examples/netcheck
	cp "$(SERIX_TEST_CA)" $(PAYLOAD_STAGE)/root/etc/serix/test-ca.der
	cp "$(SERIX_TEST_SSH)" $(PAYLOAD_STAGE)/root/etc/serix/host.pub
endif
	cp target/x86_64-unknown-none/release/examples/coreutils $(PAYLOAD_STAGE)/root/system/bin/core
	set -e; for name in ls cat echo env wc true false sleep ticks sync; do \
		ln $(PAYLOAD_STAGE)/root/system/bin/core $(PAYLOAD_STAGE)/root/ubin/$$name; \
		ln $(PAYLOAD_STAGE)/root/system/bin/core $(PAYLOAD_STAGE)/root/bin/$$name; \
	done
	ln $(PAYLOAD_STAGE)/root/system/bin/core $(PAYLOAD_STAGE)/root/bin/core
	ln $(PAYLOAD_STAGE)/root/system/bin/core $(PAYLOAD_STAGE)/root/ubin/core
	ln $(PAYLOAD_STAGE)/root/system/bin/core $(PAYLOAD_STAGE)/root/ubin/hello
	ln $(PAYLOAD_STAGE)/root/system/bin/core $(PAYLOAD_STAGE)/root/usr/bin/hello
	mkdir -p $(PAYLOAD_STAGE)/root/boot $(PAYLOAD_STAGE)/root/dev $(PAYLOAD_STAGE)/root/proc $(PAYLOAD_STAGE)/root/root
	cp payload/userland/etc/serix/policy.toml $(PAYLOAD_STAGE)/root/etc/serix/
	dd if=/dev/zero of=$(PAYLOAD_IMG) bs=512 count=$(PAYLOAD_SECTORS) 2>/dev/null
	printf '%s\n' \
		'label: gpt' \
		"start=$(PAYLOAD_BOOT_START), size=$(PAYLOAD_BOOT_SECTORS), type=0FC63DAF-8483-4772-8E79-3D69D8477DE4, name=\"serix-bootstrap\"" \
		"start=$(PAYLOAD_ROOT_START), size=$(PAYLOAD_ROOT_SECTORS), type=0FC63DAF-8483-4772-8E79-3D69D8477DE4, name=\"serix-userland\"" \
		| sfdisk --quiet $(PAYLOAD_IMG)
	mke2fs -q -F -t ext2 -b 1024 -E offset=$$(( $(PAYLOAD_BOOT_START) * 512 )) \
		-d $(PAYLOAD_STAGE)/boot $(PAYLOAD_IMG) $$(( $(PAYLOAD_BOOT_SECTORS) / 2 ))
	mke2fs -q -F -t ext4 -b 1024 -O ^has_journal,^64bit,^metadata_csum,^dir_index \
		-E offset=$$(( $(PAYLOAD_ROOT_START) * 512 )) \
		-d $(PAYLOAD_STAGE)/root $(PAYLOAD_IMG) $$(( $(PAYLOAD_ROOT_SECTORS) / 2 ))
	echo "Created $(PAYLOAD_IMG): ext2 bootstrap + ext4 userland"

QEMU_ACCEL ?= tcg
QEMU_CPU ?= max
QEMU_SMP_CPUS ?= 4
QEMU_SOCKETS ?= 1
QEMU_CORES ?= $(QEMU_SMP_CPUS)
QEMU_THREADS ?= 1
QEMU_MAXCPUS ?= $(shell expr $(QEMU_SOCKETS) \* $(QEMU_CORES) \* $(QEMU_THREADS))
QEMU_IOMMU ?= -device intel-iommu

HOST_QEMU_CPUS ?= $(shell nproc | awk '{ print ($$1 > 16) ? 16 : $$1 }')
HOST_QEMU_SOCKETS ?= $(shell lscpu -b -p=SOCKET | awk -F, '!/^#/ { seen[$$1]=1 } END { print length(seen) }')
# QEMU -smp requires a rectangular topology. Present each available host
# logical CPU as one guest core; this avoids inventing SMT siblings on hybrid CPUs.
HOST_QEMU_CORES ?= $(shell expr $(HOST_QEMU_CPUS) / $(HOST_QEMU_SOCKETS))
HOST_QEMU_THREADS ?= 1
HOST_QEMU_MAXCPUS ?= $(shell expr $(HOST_QEMU_SOCKETS) \* $(HOST_QEMU_CORES) \* $(HOST_QEMU_THREADS))

QEMU_COMMON = -machine q35,accel=$(QEMU_ACCEL) -cpu $(QEMU_CPU) -m 4G \
	-smp cpus=$(QEMU_SMP_CPUS),sockets=$(QEMU_SOCKETS),cores=$(QEMU_CORES),threads=$(QEMU_THREADS),maxcpus=$(QEMU_MAXCPUS) \
	-boot d -cdrom $(QEMU_ISO) $(QEMU_IOMMU)

run: iso
	qemu-system-x86_64 $(QEMU_COMMON) -serial stdio

# KVM host CPU passthrough with the host's socket/core/thread counts. The
# kernel currently supports 16 online CPUs; excess host logical CPUs are capped.
run-host:
	$(MAKE) run QEMU_ACCEL=kvm QEMU_CPU=host \
	  QEMU_SMP_CPUS=$(HOST_QEMU_CPUS) QEMU_SOCKETS=$(HOST_QEMU_SOCKETS) \
	  QEMU_CORES=$(HOST_QEMU_CORES) QEMU_THREADS=$(HOST_QEMU_THREADS) \
	  QEMU_MAXCPUS=$(HOST_QEMU_MAXCPUS)

run-nographic: iso
	qemu-system-x86_64 $(QEMU_COMMON) -nographic

run-gdb: QEMU_ISO = $(ISO_GDB)

run-gdb: $(ISO_GDB)
	qemu-system-x86_64 $(QEMU_COMMON) -serial stdio \
		-s -S -d int,cpu_reset -no-reboot

clean:
	rm -rf $(ISO_ROOT) $(ISO_ROOT_GDB) $(ISO) $(ISO_GDB)
	cargo clean
