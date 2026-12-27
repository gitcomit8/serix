# Serix Development Roadmap

> Last updated 2026-12-19 · x86_64 · Current release **v0.1.0 Live Userspace CLI** · Working branch `dev`

Serix is developing toward a general-purpose operating system with a native capability-based kernel and a practical native userspace. The [architecture](ARCHITECTURE.md) describes actual implementation; [userland](USERLAND.md) records the completed live CLI milestone and locked interface decisions. [VISION.md](../VISION.md) and the [Linux alternative roadmap](LINUX_REPLACEMENT_ROADMAP.md) guide long-term work.

## Current release and evidence

- [v0.0.9](https://github.com/gitcomit8/serix/releases/tag/v0.0.9) introduced the portable ISO and modern hardware APIC boot fix. A physical laptop reached Ring 3 `rsh`.
- [v0.1.0](https://github.com/gitcomit8/serix/releases/tag/v0.1.0) completes the bounded process lifecycle for the live CLI. Both GitHub Actions feature checks and the tagged ISO release completed successfully.
- QEMU BIOS and UEFI (OVMF) boot into rsh, optional ext4 data read/write, read-only root, capability denials, corrupted bootstrap recovery, shell crash/restart, and daemon failure/orphan cleanup passed. The 50-launch frame counts were constant at 63,541 with one CPU and 63,537 with four CPUs. Fifteen host capability, ulib and rsh tests passed. Physical validation of this exact v0.1.0 ISO remains outstanding.

## Completed live userspace milestone (B1–B13)

| ID | Deliverable | Status and boundary |
|---|---|---|
| B1 | Multi-device block layer | Up to eight VirtIO devices, indexed table and IRQ vectors. Concurrent completion flag remains shared. |
| B2 | GPT partitions | Primary/backup CRC and bounded partition I/O, overlap rejection and preserved numbering. Read-only backup recovery for damaged primary metadata; repair/write-back remains pending. |
| B3 | Mount syscall | Init replaces bootstrap root with read-only ext4 and optional data mount. Returning independent mount capabilities remains pending. |
| B4 | ISO payload discovery | Validated marker and ELF bootstrap, retry/recovery path. |
| B5 | Init orchestration | One normal kernel spawn; init starts daemons, loads policy, mounts and supervises rsh. Ext4d failure enters recovery; general restart policy pending. |
| B6 | Hardlinked core utilities | Host-generated hardlinks verified in guest; unlink keeps blocks and inode while links remain and frees them on the last link. Runtime link creation remains open. |
| B7 | Opaque file/directory handles | Generation tokens and directory-relative lookup verified. |
| B8 | Spawn args | Copied argv/envp and invoked-name dispatch. |
| B9 | Descriptor inheritance | Explicit standard-stream and general non-stdio inheritance, close and rollback semantics, pipelines and redirection implemented and QEMU-tested. Deep ext4 extent truncation remains open. |
| B10 | Authorization | Central table, scoped executable grants, stale/denied syscall tests. |
| B11 | Native ulib and rsh | In-tree shell and separate static utilities built against matching ABI. |
| B12 | Process teardown | Reclaim inactive PML4/user frames, recycle stacks, failed spawn and orphan cleanup. Fixed 65,536-frame pool, shared-frame accounting pending. |
| B13 | Processor state | Eager x87/SSE FXSAVE/FXRSTOR in each CPUContext, tested with distinct user patterns in prior validation. AVX/XSAVE and general migration pending. |

## Next milestone: persistent userspace and hardware support

The order below keeps each change independently bootable and verifiable. No version number or delivery date is fixed yet.

### 1. Descriptor inheritance and shell composition (B9)

Validated increment: selected child standard streams and general non-stdio descriptors share parent open-file cursors using independently derived rights. The extended 96-byte spawn request accepts up to 16 mapping/close entries and returns child tokens. Pipelines close unused endpoints; pipe EOF, last-writer lifetime and EPIPE are handled. RAM file truncation and new-file/append output are supported; truncation of deeper ext4 extent trees is pending. QEMU checks cover redirection, malformed pipelines, read-only denial, shared cursor, rollback, close and generation reuse, plus 50 starts on one and four CPUs with constant free-frame counts.

- Define native spawn inheritance semantics for opaque handles, including independent slots/generations in the child, shared `OpenFile` references and offsets, and safe attenuation of rights. No parent token becomes valid merely because a slot number matches.
- Install inherited standard streams before scheduling the child. Preserve direct init/daemon bootstrap assignments and scoped executable grants. Decide how explicit descriptor mappings/close behavior interact with existing spawn requests.
- Ensure close and abort roll back reference ownership correctly. Last-reader/last-writer pipe semantics, EOF and failed child launch must be deterministic. Preserve parent handles if child setup fails.
- Add rsh output redirection and pipelines through ordinary child execution. Test malformed pipelines, partial setup, read-only destinations, and rights denial.
- Acceptance in QEMU: `ls /bin > /tmp/list`, `cat /tmp/list`, a pipeline with data and EOF, redirection to `/mnt`, denial on read-only root, and bounded frame/descriptor use over repeated command launches. Include shared cursor and generation-reuse checks.

### 2. Native persistent storage

- Polled NVMe PCI driver with BAR mapping, admin and I/O queues, namespace identify, 512/4096-byte LBA formats, bounded completion and owned contiguous DMA buffers is implemented. Writes are enabled after QEMU read/write/readback checks.
- NVMe devices join the indexed block layer and GPT partition exposure. GPT rejects overlapping and out-of-usable-range entries, retains original GPT numbering, validates metadata bounds, and recovers from a valid backup when primary CRC/signature or reads fail on a protective GPT disk. Repair tooling remains. Per-device completion validates request identity and a bounded poll failure quarantines the device; fault-injected timeout testing remains.
- Mount a selected data partition at `/mnt` only when `serix.data=/dev/...` is set on the Limine command line. The live module is never written and unrelated disks are not auto-mounted.
- Acceptance: QEMU NVMe disk read/write/readback across reboot, simultaneous VirtIO and NVMe operation with independent selection, invalid GPT rejection, backup GPT recovery and `e2fsck` after guest writes passed. A bounded timeout for failed I/O is implemented; physical-device qualification remains pending.
- Ext4 work: [internal JBD2 replay](../ext4d/README.md#recovery-on-the-optional-data-partition) and paged HTree reads passed on Linux-created 1, 2 and 4 KiB fixtures in QEMU. Linux and Serix recovery agreed on the tested files and directory entries. Unmounted copies passed `e2fsck`. Wider metadata validation, stress testing and a journal writer remain open. Unlink now keeps inode blocks while links remain and reclaims them at zero links; runtime link creation remains open.

### 3. USB and input

- Polled xHCI controller discovery, command/event rings, transfer rings, slot/endpoint setup and root-port hotplug are implemented.
- Boot-protocol USB HID keyboard input routes into the existing keyboard queue and TTY. Hotplug disconnect/reconnect works without kernel failure.
- Acceptance: QEMU live ISO boots and accepts typed commands with `i8042=off` and a USB keyboard, and hotplug passes. External hubs, other HID classes and a physical hardware matrix remain pending.

### 4. Follow-up kernel and service foundations

- Complete general allocator and shared-frame ownership, reclaim unused kernel stack pages, and wire safe SMP shootdown into operations that require cross-CPU invalidation.
- Correct RFLAGS handling, cross-CPU wake/migration and process lookup, add concurrency stress tests, and track allocator/IPC lifetime beyond the live CLI.
- Return usable mount capabilities and document fd inheritance and service restart policy. Validate page-cache coherency, actual file mapping authorization, and shared/private mmap semantics.
- Add general ACPI power handling and controlled shutdown that flushes writable storage. Current shutdown supports QEMU Q35; supported FADT reset registers may reboot real hardware.

## Subsequent dependency-ordered gates

| Order | Work | Acceptance |
|---|---|---|
| 5 | General allocator and memory ownership; scheduler/IPC lifetime | Repeated alloc/free across CPUs, mapped-frame references survive aliases, acknowledged shootdown precedes reuse, stress exits without leaked frames/ports. |
| 6 | Process table, wait across CPUs, exec image replacement, fork/clone and TLS | Child wait and parent/orphan recovery, independent process state or explicitly shared VM, correct descriptor lifetime and x87/SSE state. |
| 7 | Signals/events, sleep/timers, clocks and libc-facing native ABI | Interrupted blocking calls, handler return, timeouts, thread synchronization, ABI tests; no kernel fault on invalid input. |
| 8 | Ethernet (VirtIO-net reference then hardware), DMA safety, network stack | Packet Tx/Rx, ARP, IP, ICMP, UDP, TCP, DHCP, DNS, socket capabilities, loopback and integration tests. |
| 9 | POSIX facade and dynamic loader, install/update and package tooling | Independent C/Rust programs, shared library loading and thread runtime, reproducible writable installation and recovery, basic package operations. |
| 10 | Broader hardware and desktop | USB/input, power/thermal, display/GPU and audio, driver isolation, compositor, networking and development workflow with a published hardware matrix. |

Keep each gate as a separately tested increment on `dev`. The release workflow remains tag-driven and version changes require an explicit release decision.

## Phased implementation map

| Phase | Current state | Remaining deliverables / acceptance |
|---|---|---|
| 1 Foundation | Limine, higher-half mapping, fixed 1 MiB heap at `0xFFFF_C000_0000_0000`, serial, APIC and IDT operational | General full-RAM/frame allocator, per-CPU exception stack qualification |
| 2 Infrastructure | Static ELF launch, native syscall entry with 35 v0.1.0 calls (36 development calls), capability spaces, framebuffer, PS/2 | Stable ABI versioning, wider runtime APIs, complete input stack |
| 3 Scheduling/IPC/block | WFQ, priority inheritance, local run queues, port IPC, VirtIO multi-device, x87/SSE | SMP correctness/migration, shared completion fix, port lifetime, measured scheduling/IPC performance |
| 4 Filesystem/storage | VFS mount table, FAT32 R/W implementation, ext2 bootstrap, ext4d proxy, primary GPT, optional data disk, VirtIO + NVMe, backup GPT recovery | Ext4 recovery/validation, runtime link creation, deep extent truncation, unified cache/writeback |
| 5 LES | Policy snapshot, path matching, Ring 3 policyd, audit ring | Policy coverage/deny semantics, complete audit/accountability and interoperability |
| 6 Capability enforcement | 31 protected native numbers at v0.1.0 plus development calls, four unprotected, generation checks, scoped grants and descriptor inheritance | fork/exec contracts, delegation/revocation stress and adversarial tests |
| 7 Hardware | ACPI inventory, xAPIC/x2APIC, MP callbacks, IPI mailboxes, PCI BAR/MSI-X inventory, polled NVMe and xHCI keyboard, Q35 power | General interrupts/ACPI power, IOMMU isolation, USB hubs/other HID, physical compatibility matrix |
| 8 Userspace | ISO-only Ring 3 init/rsh, argument and status propagation, bounded process lifecycle, pipelines/redirection, selected NVMe/VirtIO persistence | Native runtime expansion, install/update path |
| 9 Networking | Planned | Ethernet driver, network stack, socket ABI, DHCP and DNS, network capability model |
| 10 Tooling and performance | CI automated boot/userland checks, tagged ISO publication, serial/framebuffer diagnostics, GDB | Broader tests, performance baselines, fuzzing, crash reports, release qualification |

## Cross-cutting constraints

- Keep the system image read-only, with initialization in Ring 3 init and a Ring 0 recovery path. Build and test the complete ISO on every meaningful kernel/userland change.
- Maintain generation validation and explicit rights checks before observable effects. New syscalls need dispatch metadata and error-path tests. Prefer native ABI contracts and intentional compatibility layers.
- Preserve inactive-address-space ownership before reclamation. The v0.1.0 stack pool caches mappings by size. General shared-frame lifecycle, cleanup of IPC ports, migration and TLB invalidation require dedicated work.
- The LAPIC preemption pause must span timer startup through boot diagnostics. CPU topology detection is diagnostic; do not assume APIC IDs are logical indices or P/E core affinity is implemented.
- Validate storage changes on disposable fixtures before physical disk writes. Keep release notes in `CHANGELOG.md` and report actual measured test/hardware evidence.

## Longer horizon

General-purpose OS requirements include robust VM and process/thread lifecycle (fork/clone/execve, dynamic linking, signals), POSIX-compatible runtime as appropriate, networking, IOMMU/driver isolation, reliable native storage and device support, package and update tooling, graphics/compositor and developer applications. See [long-term roadmap](LINUX_REPLACEMENT_ROADMAP.md) and [v1.0 checklist](CHECKLIST_v1.md). These are strategic goals with individual acceptance gates, not part of the completed v0.1.0 live CLI.

## Development workflow

Current maintainer instruction is to use only `dev` until further notice. Update documentation alongside code and validate changes with the appropriate [contribution](../CONTRIBUTING.md) and [testing](../README.md#build-and-run) procedures. Published releases and their histories are recorded in [CHANGELOG.md](../CHANGELOG.md).
