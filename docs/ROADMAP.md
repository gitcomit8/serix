# Serix Development Roadmap

> Last updated 2026-12-21 · x86_64 · Current release **v0.1.0 Live Userspace CLI** · Working branch `dev`

Serix is developing toward a general-purpose operating system with a native capability-based kernel and a practical native userspace. The [architecture](ARCHITECTURE.md) describes actual implementation; [userland](USERLAND.md) records the completed live CLI milestone and locked interface decisions. [VISION.md](../VISION.md) and the [Linux alternative roadmap](LINUX_REPLACEMENT_ROADMAP.md) guide long-term work.

## Current release and evidence

- [v0.0.9](https://github.com/gitcomit8/serix/releases/tag/v0.0.9) introduced the portable ISO and modern hardware APIC boot fix. A physical laptop reached Ring 3 `rsh`.
- [v0.1.0](https://github.com/gitcomit8/serix/releases/tag/v0.1.0) completes the bounded process lifecycle for the live CLI. Both GitHub Actions feature checks and the tagged ISO release completed successfully.
- QEMU BIOS and UEFI (OVMF) boot into rsh, optional ext4 data read/write, read-only root, capability denials, corrupted bootstrap recovery, shell crash/restart, and daemon failure/orphan cleanup passed. The 50-launch frame counts were constant at 63,541 with one CPU and 63,537 with four CPUs. Fifteen host capability, ulib and rsh tests passed. Physical validation of the exact tagged v0.1.0 ISO remains outstanding.
- On 2026-12-21 Ayaan reported that a live ISO reached Ring 3 `rsh` on both a desktop and a laptop, but neither accepted keyboard input. On the desktop, USB devices appeared unpowered. The tested ISO build was not identified by commit.

## Completed live userspace milestone (B1–B13)

| ID | Deliverable | Status and boundary |
|---|---|---|
| B1 | Multi-device block layer | Up to eight VirtIO devices, indexed table and IRQ vectors. Concurrent completion flag remains shared. |
| B2 | GPT partitions | Primary/backup CRC and bounded partition I/O, overlap rejection and preserved numbering. Read-only backup recovery for damaged primary metadata; repair/write-back remains pending. |
| B3 | Mount syscall | Init replaces bootstrap root with read-only ext4 and optional data mount. Returning independent mount capabilities remains pending. |
| B4 | ISO payload discovery | Validated marker and ELF bootstrap, retry/recovery path. |
| B5 | Init orchestration | One normal kernel spawn; init starts daemons, loads policy, mounts and supervises rsh. Ext4d failure enters recovery; general restart policy pending. |
| B6 | Hardlinked core utilities | Host-generated hardlinks verified in guest; runtime link/unlink accounting remains open. |
| B7 | Opaque file/directory handles | Generation tokens and directory-relative lookup verified. |
| B8 | Spawn args | Copied argv/envp and invoked-name dispatch. |
| B9 | Descriptor inheritance | Explicit standard-stream and additional descriptor mappings, pipelines and output redirection implemented. Deep ext4 extent truncation remains storage follow-up. |
| B10 | Authorization | Central table, scoped executable grants, stale/denied syscall tests. |
| B11 | Native ulib and rsh | In-tree shell and separate static utilities built against matching ABI. |
| B12 | Process teardown | Reclaim inactive PML4/user frames, recycle stacks, failed spawn and orphan cleanup. Fixed 65,536-frame pool, shared-frame accounting pending. |
| B13 | Processor state | Eager x87/SSE FXSAVE/FXRSTOR in each CPUContext, tested with distinct user patterns in prior validation. AVX/XSAVE and general migration pending. |

B9 development validation (2026-12-21): the explicit descriptor mapping probe passed in QEMU, including inherited pipe data and EOF, rights attenuation, cursor sharing, closing either side independently and stale-token rejection. The ordinary BIOS and OVMF UEFI ISO reached rsh, and the full userland matrix passed, including malformed pipelines, failed stage launch, RAM and data-volume redirection, and recovery. Fifty launches on each of one and four CPUs held free-frame counts at 63,540 and 63,536 respectively. All 15 host tests passed.

## Next milestone: native userspace expansion and filesystem design

The maintainer selected native userspace expansion as the next development priority on 2026-12-21, followed by filesystem reliability and discussion of the installed filesystem hierarchy. Keep each increment independently bootable and verifiable.

### Active development: userspace runtime

- Implemented environment access in ulib, explicit shell exports, working-directory hints and additional stream utilities. QEMU verified exported variables in children and pipeline stages, relative file lookup, stream counts and exit status. Fifty launches on one and four CPUs held free-frame counts at 63,534 and 63,530 respectively.
- Native nonblocking waits and shell background jobs are implemented, including EOF on background stdin, idle process reaping, and retained exit status. The targeted QEMU background job test and the full userland regression matrix passed, with zero frame-count drift at 63,534 and 63,530 free frames over 50 launches on one and four CPUs. Next, define a capability-aware exec replacement contract and establish independent process memory ownership before fork/clone and TLS.
- Expand clocks, timers, events and signals, then the native runtime and application build workflow.
- The maintainer selected a writable Serix-native installed hierarchy with `/proc`, `/dev`, `/home`, `/etc` and `/ubin`, and shared system binaries and libraries. The [filesystem hierarchy design](FHS.md) records the decisions and open package and mount questions. The first live FHS migration places shared coreutils in `/system/bin/core` and user commands in `/ubin`, with init delegating the native search directory. QEMU verified the native inode sharing, denied spawn through an ordinary /ubin lookup, and booted a disposable payload using the legacy /bin fallback. Service relocation and persistent storage follow.

### 1. Bare-metal keyboard input (initial hardware acceptance passed)

The current input driver receives legacy PS/2 scancodes. PCI enumeration identifies xHCI controllers. The initial native xHCI driver maps BAR0, transfers firmware ownership, resets the controller, sets up DMA and command/event rings, and powers root ports. A QEMU controller completed a No-Op command and reached rsh with PS/2 disabled. Directly attached low/full/high-speed USB boot keyboards are enumerated and feed the shared keyboard buffer through polled interrupt-IN transfers. QEMU USB-only input, transfer/event ring wraparound and disconnect/reconnect passed on one and four CPUs. Ayaan subsequently reported working laptop keyboard input and desktop USB keyboard input on some ports. The laptop boot transcription reports two xHCI controllers with all 19 root ports powered, no USB keyboards enumerated and PS/2 ready. Hub support, non-boot HID protocols, remaining desktop ports and physical hotplug qualification are follow-up items.

- Implemented ACPI legacy keyboard presence detection, MADT IRQ1 routing to the BSP, bounded i8042 scanning setup and a polling fallback. Visible keyboard readiness and failure diagnostics are available on the framebuffer. QEMU PS/2 input passed with IRQ1 deliberately masked, proving the polled fallback; the full standard userland matrix and six host ACPI tests passed. Laptop I2C HID remains a separate hardware-dependent path.
- Implement xHCI firmware ownership handoff, controller reset, MMIO and DMA setup, power and reset of root ports, command/event rings, transfer rings, enumeration and device lifetime. Use bounded timeouts and preserve other boot paths when a controller fails.
- Enumerate USB HID boot keyboards, read interrupt-IN reports, translate keys and modifiers, and feed the same input buffer used by Ring 3 rsh and recovery kshell. Add hub support and hotplug as needed for the physical machines. Investigate laptop I2C HID if neither USB nor i8042 exposes its internal keyboard.
- Acceptance: QEMU BIOS/UEFI USB-only input and hotplug passed, with the legacy input regression matrix also passing. Initial physical laptop and desktop input works as reported by the maintainer. Remaining port coverage, USB disconnect/reconnect and the laptop heartbeat warning are tracked in [physical qualification](KEYBOARD_TESTING.md).

### 2. Native persistent storage

- Start with NVMe PCI enumeration, BAR mapping and controller initialization, admin and I/O queues, namespace identify, bounded polling/completion, and block read path. Define safe DMA buffer ownership and errors. Add writes only after read correctness is demonstrated on a disposable image.
- Integrate a native device into the indexed block layer and GPT partition exposure. GPT now rejects overlapping and out-of-usable-range entries, retains original GPT numbering, validates metadata bounds, and recovers from a valid backup when primary CRC/signature or reads fail on a protective GPT disk. Repair tooling remains. Per-device used-ring completion now validates request identity and quarantines a device on bounded poll failure; end-to-end concurrent multi-device testing remains.
- Mount a selected data partition at `/mnt` without modifying the live module or silently writing unrelated disks. A GPT partition named `serix-data` is auto-provisioned on first boot with the FHS home hierarchy and `/tmp` (idempotent; conflicting regular files are preserved and reported as unavailable). Disk-backed `/tmp` is volatile by contract and purged recursively at every boot. Validated in QEMU across disposable 64 MiB images with host `e2fsck -fn`. Use explicit test-device selection while hardware support is experimental.
- Acceptance: QEMU NVMe disk read/write/readback across reboot, simultaneous VirtIO and NVMe operation with independent completion, invalid GPT rejection and a bounded timeout for failed I/O, followed by qualification on a physical device.
- Ext4 work: journal replay is still unimplemented and HTree directories are refused uniformly on mutation. Live-mount gating now rejects unsupported feature flags and geometry, unlink/truncate/rmdir keep e2fsck-consistent metadata (link-count-aware unlink, zeroed inode-table slot on inode release, valid empty extent roots), and runtime hardlinks use correct inode accounting with final-link block/inode reclamation. Validated with `e2fsck -fn` on disposable QEMU fixtures; Linux image interoperability and journal replay remain open.

### 3. Follow-up kernel and service foundations

- Complete general allocator and shared-frame ownership, reclaim unused kernel stack pages, and wire safe SMP shootdown into operations that require cross-CPU invalidation.
- Correct RFLAGS handling, cross-CPU wake/migration and process lookup, add concurrency stress tests, and track allocator/IPC lifetime beyond the live CLI.
- Return usable mount capabilities and document fd inheritance and service restart policy. Validate page-cache coherency, actual file mapping authorization, and shared/private mmap semantics.
- Add general ACPI power handling and controlled shutdown that flushes writable storage. Current shutdown supports QEMU Q35; supported FADT reset registers may reboot real hardware.

## Subsequent dependency-ordered gates

| Order | Work | Acceptance |
|---|---|---|
| 4 | General allocator and memory ownership; scheduler/IPC lifetime | Repeated alloc/free across CPUs, mapped-frame references survive aliases, acknowledged shootdown precedes reuse, stress exits without leaked frames/ports. |
| 5 | Process table, wait across CPUs, exec image replacement, fork/clone and TLS | Child wait and parent/orphan recovery, independent process state or explicitly shared VM, correct descriptor lifetime and x87/SSE state. |
| 6 | Signals/events, sleep/timers, clocks and libc-facing native ABI | Interrupted blocking calls, handler return, timeouts, thread synchronization, ABI tests; no kernel fault on invalid input. |
| 7 | Ethernet (VirtIO-net reference then hardware), DMA safety, network stack | Packet Tx/Rx, ARP, IP, ICMP, UDP, TCP, DHCP, DNS, socket capabilities, loopback and integration tests. |
| 8 | POSIX facade and dynamic loader, install/update and package tooling | Independent C/Rust programs, shared library loading and thread runtime, reproducible writable installation and recovery, basic package operations. |
| 9 | Broader hardware and desktop | USB/input, power/thermal, display/GPU and audio, driver isolation, compositor, networking and development workflow with a published hardware matrix. |

Keep each gate as a separately tested increment on `dev`. The release workflow remains tag-driven and version changes require an explicit release decision.

## Phased implementation map

| Phase | Current state | Remaining deliverables / acceptance |
|---|---|---|
| 1 Foundation | Limine, higher-half mapping, fixed 1 MiB heap at `0xFFFF_C000_0000_0000`, serial, APIC and IDT operational | General full-RAM/frame allocator, per-CPU exception stack qualification |
| 2 Infrastructure | Static ELF launch, native syscall entry with 35 v0.1.0 calls (36 development calls), capability spaces, framebuffer, PS/2 | Stable ABI versioning, wider runtime APIs, complete input stack |
| 3 Scheduling/IPC/block | WFQ, priority inheritance, local run queues, port IPC, VirtIO multi-device, x87/SSE | SMP correctness/migration, shared completion fix, port lifetime, measured scheduling/IPC performance |
| 4 Filesystem/storage | VFS mount table, FAT32 R/W implementation, ext2 bootstrap, ext4d proxy, primary GPT, optional data disk | Ext4 recovery/validation, hardlinks, unified cache/writeback, GPT robustness, native storage |
| 5 LES | Policy snapshot, path matching, Ring 3 policyd, audit ring | Policy coverage/deny semantics, complete audit/accountability and interoperability |
| 6 Capability enforcement | 31 protected native numbers at v0.1.0 plus the development output-open call, four unprotected, generation checks and scoped grants | Fork/exec contracts, delegation/revocation stress and adversarial tests |
| 7 Hardware | ACPI inventory, xAPIC/x2APIC, MP callbacks, IPI mailboxes, PCI BAR/MSI-X inventory, Q35 power | General interrupts/ACPI power, IOMMU isolation, NVMe, xHCI, physical compatibility matrix |
| 8 Userspace | ISO-only Ring 3 init/rsh, argument and status propagation, bounded process lifecycle | Persistence, native runtime expansion, install/update path |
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

Native monotonic BSP ticks and scheduler-backed relative sleeps are available.
A dedicated low-priority BSP idle task keeps timer interrupts active when all
user tasks block. QEMU verified immediate, foreground and background sleep
with one and four CPUs. Clock calibration and asynchronous signals remain
future work.

Exited processes now release the inactive user image and kernel stack even
when their parent defers `WAIT`. The local zombie record retains its PID and
exit status until collected. The kernel adopts orphaned children, which report
parent PID zero. `WAIT` validates the writable status mapping before consuming
a record. QEMU verified early resource reclamation while the parent slept
in a replacement image and subsequent init wait/respawn on one and four CPUs.

Native `FORK` now creates an independent, eagerly copied address space with
explicitly attenuated inode grants and preserved descriptor cursors. QEMU
verified fork/exec and wait status, private memory, omitted grants, shared
cursors and failed duplicate-grant rollback on one and four CPUs. Shared
address-space clone and TLS still require VM ownership and thread lifecycle.

Child-directed termination signals now require SIGNAL authority and are
delivered at user-return or user-mode timer boundaries. Timer sleepers are
woken before termination. New processes start at the parent virtual runtime
to avoid starving the parent behind a fresh CPU-bound child. QEMU verified
termination via signals 15 and 9 and denial of unrelated PID requests on one
and four CPUs. Pipe/IPC cancellation, handlers and masks remain pending.

Native `CLONE` now creates a local shared-address-space task with a distinct
caller-provided user stack, private kernel stack and explicitly attenuated
capabilities. User address spaces are reference-counted across tasks, and
blocking syscall buffers are staged in kernel memory. QEMU verified shared
memory, child join, stack conflict refusal, exec refusal while shared,
selected descriptor rights and lifetime after the parent exits on one and
four CPUs. TLS, general thread groups, migration and concurrent VMA mutation
remain follow-up work.
