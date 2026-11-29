# raspberry-pi-ir-hat, for the Raspberry Pi 3B+ (aarch64-unknown-none-softfloat).
#
#   make                               build target/kernel8.img
#   make test                          run the ir-remote crate's tests on the host
#   make sdcard                        a blank card's worth -> target/ir-sdcard.tgz
#   make bundle HOST=basement-ir.local update a running board over the network
#   make bundle-kernel HOST=...        the same, kernel only (smaller, faster)
#   make pre-commit                    build, fmt, clippy, test, kernel
#
# `cargo objcopy` needs cargo-binutils; `bundle` needs the rpi-loader CLI:
#   cargo install cargo-binutils rpi-loader

TARGET := aarch64-unknown-none-softfloat
KERNEL := kernel8.img
HOST_TARGET := $(shell rustc -vV | sed -n 's/^host: //p')

banner = @printf '\n\033[1;36m%s\n=========================================================\033[0m\n' '$(1)'

.NOTPARALLEL:
.PHONY: kernel build firmware bundle bundle-kernel sdcard test fmt fmt-check clippy pre-commit clean

kernel: build
	$(call banner,kernel)
	cargo objcopy --release --target $(TARGET) -- -O binary target/$(KERNEL)
	@echo "target/$(KERNEL)"

build:
	$(call banner,build ($(TARGET)))
	cargo build --release --target $(TARGET)

# Raspberry Pi's boot firmware, from a pinned release, checked against
# firmware.sha256 before it is kept.
FIRMWARE_REF := 1.20260824
FIRMWARE_URL := https://raw.githubusercontent.com/raspberrypi/firmware/$(FIRMWARE_REF)/boot
FIRMWARE_FILES := bootcode.bin fixup.dat start.elf

firmware: $(addprefix vendor/,$(FIRMWARE_FILES))

vendor/%: firmware.sha256
	@mkdir -p vendor
	@echo "fetching $* from raspberrypi/firmware $(FIRMWARE_REF)"
	@curl -fsSL --proto '=https' -o $@.part $(FIRMWARE_URL)/$*
	@expected=$$(awk -v name="$*" '$$2 == name { print $$1 }' firmware.sha256); \
	 actual=$$(sha256sum < $@.part | cut -d' ' -f1); \
	 if [ -z "$$expected" ] || [ "$$expected" != "$$actual" ]; then \
	   echo "$*: checksum mismatch (expected $$expected, got $$actual)" >&2; \
	   rm -f $@.part; exit 1; \
	 fi
	@mv $@.part $@

CONFIG := $(if $(wildcard ir.toml),ir.toml,ir.toml.example)
SDCARD_DIR := target/sdcard

# The whole card's worth (kernel, firmware, config.txt, web pages) as an OTA
# bundle. The board's settings file is not in it, so an update keeps them.
bundle: kernel firmware
	$(call banner,bundle)
	rpi-loader bundle bundle.toml \
	  $(if $(strip $(HOST)),--upload "http://$(HOST)/api/v1/ota") \
	  $(if $(strip $(SDCARD)),--sdcard "$(SDCARD)")

bundle-kernel: kernel
	$(call banner,bundle-kernel)
	rpi-loader bundle bundle-kernel.toml \
	  $(if $(strip $(HOST)),--upload "http://$(HOST)/api/v1/ota") \
	  $(if $(strip $(SDCARD)),--sdcard "$(SDCARD)")

sdcard: kernel firmware
	$(call banner,sdcard)
	@echo "settings from $(CONFIG)"
	rm -rf ./$(SDCARD_DIR)
	mkdir -p $(SDCARD_DIR)
	cp target/$(KERNEL) $(SDCARD_DIR)/KERNEL8.IMG
	cp -r www $(SDCARD_DIR)/WWW
	cp vendor/bootcode.bin $(SDCARD_DIR)/BOOTCODE.BIN
	cp vendor/start.elf $(SDCARD_DIR)/START.ELF
	cp vendor/fixup.dat $(SDCARD_DIR)/FIXUP.DAT
	cp config.txt $(SDCARD_DIR)/CONFIG.TXT
	cp $(CONFIG) $(SDCARD_DIR)/ir.toml
	tar -czf target/ir-sdcard.tgz -C $(SDCARD_DIR) .
	@tar -tzf target/ir-sdcard.tgz
	@echo "target/ir-sdcard.tgz: unpack onto a blank card's FAT32 boot partition"

test:
	$(call banner,test (ir-remote on $(HOST_TARGET)))
	cargo test -p ir-remote --target $(HOST_TARGET)

fmt:
	cargo fmt --all

fmt-check:
	cargo fmt --all -- --check

clippy:
	$(call banner,clippy)
	cargo clippy --release --target $(TARGET) -- -D warnings
	cargo clippy -p ir-remote --target $(HOST_TARGET) --all-targets -- -D warnings

pre-commit: build fmt clippy test kernel
	@echo ""
	@echo "Complete!"

clean:
	cargo clean
