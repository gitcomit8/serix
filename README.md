# Serix

Serix is an experimental x86_64 operating system written in `#![no_std]` Rust. It uses a Limine boot flow, a Ring 0 kernel, and a small Ring 3 userspace. See the [development roadmap](docs/ROADMAP.md) for work organized around boot and runtime invariants.

## Live userspace

[Download v0.1.0 ISO](https://github.com/gitcomit8/serix/releases/tag/v0.1.0) · [Release history](CHANGELOG.md)

The v0.1.0 Live Userspace CLI boots a self-contained ISO into Ring 3 `rsh`, supervises the shell with init, and reclaims process memory after exit. The preceding v0.0.9 ISO reached the shell on a physical laptop. See [userland validation](docs/USERLAND.md#b12--lifecycle-and-reclamation) and the [changelog](CHANGELOG.md).

## Implementation status

“Implemented & Tested in QEMU” means the capability has an implementation and its documented QEMU validation has passed. “Partial” means some path exists but the named subsystem or its acceptance criteria are incomplete. “Planned / Stubbed” means there is no complete runnable implementation.

| Subsystem | Status | What runs today |
|---|---|---|
| APIC | **Implemented & Tested in QEMU** | Local APIC, I/O APIC routing, legacy PIC masking, LAPIC periodic timer, and x2APIC mode when CPUID exposes it, including fixed-IPI send with acknowledged per-CPU mailboxes. PIT/HPET are not used as the runtime timer. |
| PIT / HPET | **Planned / Stubbed** | No PIT or HPET timer driver; scheduling ticks use the LAPIC timer. |
| SMP AP startup | **Implemented & Tested in QEMU** | Limine MP starts AP callbacks; APs initialize per-CPU state, per-CPU WFQ run queues, and priority inheritance, then enter the idle loop. Maximum configured per-CPU slots: 16; work stealing is not validated. |
| PCI enumeration | **Implemented & Tested in QEMU** | Configuration-space scan enumerates PCI devices, supplies VirtIO block discovery, and provides bounded MSI-X layout metadata for NVMe/xHCI inventory. MSI-X is not enabled or assigned, and there is no hotplug or resource manager. |
| ACPI | **Partial** | RSDP/root-table validation plus MADT, FADT, and DMAR decoding are used for boot-time topology discovery. FADT supplies the reset register and QEMU Q35 power control port. APIC routing and IOMMU programming remain separate. |
| Capability enforcement | **Partial** | Per-task capability spaces with `(slot, generation)` references, a central per-syscall authorization table, transitive revocation, validation epochs, and a bounded audit ring at `/proc/serix/cap-audit`. Protected syscalls validate authority before dispatch; scoped spawn and service grants constrain launch privileges. |
| LES policy bridge | **Implemented & Tested in QEMU** | Explicit allow/deny path rules from `/etc/serix/policy.toml` are evaluated in-kernel; unmatched paths and no-policy boots default to allow. `policyd` answers queries when no local snapshot is loaded, and `SYS_POLICY_RELOAD` swaps snapshots transactionally. Audit pagination and device/IPC rules are pending. |
| VFS & mount table | **Implemented & Tested in QEMU** | Init replaces the ext2 bootstrap root with read-only ext4 and mounts optional writable data at `/mnt`. Independent mounts preserve `/dev`, `/proc`, `/tmp` and `/root`. |
| Block layer & partitions | **Implemented & Tested in QEMU** | A table of up to 8 VirtIO-blk devices, each with its own IRQ vector and ISR status address, replaces the old single-device singleton. `fs/src/gpt.rs` validates the GPT header and entry array by CRC32 and rejects corrupt tables whole; `PartitionDev` presents each partition as an offset `BlockDev`. Only the primary GPT is read; overlap checks, MBR fallback, and write-back of partition tables are not implemented. |
| FAT32 | **Implemented & Tested in QEMU** | BPB parsing, cluster-chain traversal and allocation, 8.3 + LFN directory entries, file read/write, `mkdir`, and `unlink`; images written by Serix were validated with Linux mount interop. |
| Page cache & mmap | **Partial** | A 256-page LRU cache is initialized at boot and experimental VMA demand loading uses process-owned frames. The cache is not yet used by the FAT32/ext4 read/write paths and has no unified writeback. |
| Driver Manager | **Planned / Stubbed** | No userspace driver manager or Ring 3 driver-server framework. VirtIO-blk initialization is orchestrated in kernel code. |
| BlockDaemon | **Planned / Stubbed** | No BlockDaemon. The VirtIO-blk driver runs in Ring 0 and exposes a VFS block-device inode. |
| NetDaemon | **Planned / Stubbed** | No network driver, network daemon, or TCP/IP stack. |
| InputDaemon | **Planned / Stubbed** | No InputDaemon. PS/2 and directly attached USB boot keyboard input are handled in Ring 0 on dev. |
| ext4 | **Partial** | The live daemon serves two journal-free ext4 volumes through kernel VFS proxies. Journal replay, general image interoperability and malformed metadata handling need further testing. |

These statuses describe the implementation in this repository, not a compatibility or stability promise. See the [roadmap](docs/ROADMAP.md) for phase goals and completion criteria.

## Architecture at a glance

```text
Ring 3 userspace                         Ring 0 kernel
┌──────────────────────┐                 ┌────────────────────────────┐
│ ext4d (partial)      │◄── IPC ────────►│ syscall entry, capability  │
│ policyd              │   queued ports  │ checks, IPC, scheduler,    │
│ init / rsh / tools   │                 │ VFS core, ext4 VFS proxy   │
└──────────────────────┘                 │ PCI + VirtIO-blk + PS/2    │
                                         └──────────────┬─────────────┘
                                                        │ DMA/MMIO
                                                  hardware / QEMU
```

IPC is port-based. `send` enqueues a fixed-size message; receive can be non-blocking or block the receiver until a message arrives. A direct-message fast path exists for a waiting receiver, but the API is not synchronous rendezvous: a sender does not wait for the receiver to accept the message. Notifications use a separate event mechanism.

There is currently no userspace DMA or MMIO delegation to BlockDaemon or NetDaemon: neither daemon exists. VirtIO-blk BAR access and DMA queue/buffer setup happen in Ring 0; the current DMA address model uses HHDM physical addresses and has no IOMMU isolation. ext4 parsing/operations run in the `ext4d` Ring 3 process when invoked through the VFS proxy; the kernel retains the VFS core and proxy stubs.

“Hybrid” alone can describe different privilege layouts. Serix's current concrete split is the one above: core scheduling, memory, IPC, VFS dispatch, interrupt handling, PCI enumeration, and VirtIO-blk are in Ring 0; `ext4d` and `policyd` are userspace processes. Many planned userspace servers are not implemented.

## Build and run

Requirements:

- Rust nightly with the `x86_64-unknown-none` target and `rust-src` component. The pinned channel is `nightly` in [`rust-toolchain.toml`](rust-toolchain.toml); install with `rustup toolchain install nightly --component rust-src --target x86_64-unknown-none`.
- GNU Make, Git, QEMU (`qemu-system-x86_64`), and `xorriso`.
- `sfdisk` and `mke2fs` for GPT and filesystem construction. The extended QEMU tests also use Python 3, GNU binutils and `debugfs`.

```sh
git clone --branch dev https://github.com/gitcomit8/serix.git
cd serix
make run
```

Build with `make iso`. Each build refreshes the [rsh repository](https://github.com/gitcomit8/rsh) on `main` under `target/build/rsh`, builds it with the current Serix `ulib`, and installs the ELF at `/usr/bin/rsh` in the payload. `make rsh` runs the same refresh and build by itself. A compatible prebuilt ELF can be selected explicitly with `RSH_BIN=/path/to/rsh`. The release artifact is **`serix.iso`**. Write it as a raw image to your boot USB or boot it directly in QEMU with `make run`. Limine loads the kernel and the bundled system image from that same medium. It fetches no programs at boot. The normal session uses a read-only root with RAM-backed `/tmp` and `/root`, which reset on reboot. Use `clear` to erase both displays, `reboot` to restart the guest, or `shutdown` to power off QEMU.

At the framebuffer prompt, try `ls -i /bin`, `run hello Ayaan`, and `exit 7`. Init reports the exit status and starts a new shell. The development ISO supports i8042-compatible keyboards and directly attached USB HID boot keyboards over xHCI. Laptop I²C HID and USB hub support remain open. The maintainer has confirmed working keyboard input on a physical laptop and some USB ports on a desktop. Further USB port and hotplug qualification is in progress. See [keyboard testing](docs/KEYBOARD_TESTING.md).

Run `make iso data`, `scripts/boot-smoke.sh`, and `python3 scripts/userland-smoke.py` for ISO-only, one/four CPU launch reclamation, keyboard, power, recovery, authorization and optional writable-volume checks. Run `python3 scripts/userland-smoke.py --usb-keyboard-only` to exercise native USB input with PS/2 disabled. The default QEMU boot attaches only the ISO. See the [userland layout](payload/README.md).

For UEFI testing, the ISO includes Limine's UEFI boot image. Install OVMF from your host distribution and boot with its code image and a private writable copy of the firmware variables. Firmware paths vary by distribution. v0.1.0 has passed local OVMF and BIOS boot and both CI runs. The exact v0.1.0 release ISO has yet to be physically qualified.

## Documentation

- [Complete documentation index](docs/README.md)
- [Roadmap](docs/ROADMAP.md) — phases, invariants, status, and acceptance checks
- [Architecture](docs/ARCHITECTURE.md) — privilege split, IPC, and subsystem boundaries
- [Boot process](docs/BOOT_PROCESS.md)
- [Contributing](CONTRIBUTING.md)

## License

Dual licensed under [MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE). See [LICENSE](LICENSE) for the licensing notice.
