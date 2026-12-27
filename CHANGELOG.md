# Changelog

## [Unreleased]

### Added

- Linux HTree lookup and paged directory listing. New directories use the linear layout.
- Replace the private log format with internal JBD2 recovery for selected ext4 data partitions, followed by read-only service.
  The formatter creates journal-free filesystems. [Recovery limits](ext4d/README.md#recovery-on-the-optional-data-partition)
  and [Linux/QEMU fixtures](scripts/journal-smoke.py) describe the tested subset.
- VirtIO-blk negotiates write-through to order recovery writes.
- Explicit spawn standard-stream and general non-stdio descriptor inheritance: 96-byte `SYS_SPAWN` request with up to 16 map/close entries, attenuated rights, shared open-file cursors, child-token results, rollback on failed setup, and `ulib` wrappers `spawn_at_with_stdio_fds`, `fd_inherit` and `fd_close`.
- Shell pipelines, RAM and inline-extent ext4 output truncation, new-file redirection and append. Pipe drop handling is atomic, and tests cover malformed pipelines, read-only destinations, early reader close (EPIPE path), shared cursor, rollback, close and generation reuse.
- Generic polled xHCI driver with boot-protocol USB HID keyboard support, hotplug and input routing into the existing keyboard queue. QEMU typing works with PS/2 absent, and disconnect/reconnect passes.
- Generic polled NVMe driver with owned contiguous DMA regions, admin/I/O queues, 512/4096-byte LBA support, bounded completion and quarantine, plus `/dev/nvme0n1` and GPT partition exposure.
- Explicit data-device selection with `serix.data=/dev/...` on the Limine command line; `the default selects a compatible journal-free partition named `serix-data`. An invalid explicit selector disables automatic selection.
- Strict GPT partition bounds and overlap rejection, retaining original GPT entry numbers, with validated backup metadata recovery.
- Ext4 unlink now keeps inode blocks while other links remain and reclaims blocks/inode on the last link.

- Begin the native filesystem hierarchy migration with `/system/bin/core`, the shared executable inode, and capability-scoped user commands in `/ubin`.
- Shell background child management through `start`, `jobs` and `wait`, with nonblocking idle reaping and closed terminal input.
- Native userspace environment access, explicit shell exports and current directory propagation, shared path resolution, and `env`, `wc`, `true` and `false` utilities.
- Native xHCI controller initialization, ownership handoff, DMA rings, root-port power and directly attached USB boot keyboard input with hotplug.
- ACPI-aware i8042 initialization after USB firmware handoff, MADT IRQ1 routing to the actual BSP and polling fallback for legacy keyboards.
- ACPI PM timer hardware deadlines for USB port power, reset recovery and command completion, with a visible boot keyboard status summary.

### Documentation

- Record the proposed writable Serix-native filesystem hierarchy and shared application dependencies.

- Reconcile the v0.1.0 architecture, native ABI, boot flow, memory ownership, hardware and subsystem references with the released implementation and test evidence.
- Consolidate the development and long-term roadmaps into [eight milestones](docs/ROADMAP.md), starting with storage reliability.

## [v0.1.0] - 2026-12-19

The Live Userspace CLI milestone completes the process lifecycle for the self-contained live ISO introduced in v0.0.9. Init supervises the Ring 3 shell, which launches unprivileged programs using generation-checked handles and scoped executable grants.

### Added

- Physical frame reuse and accounting, user address-space and page-table reclamation on child reap, and a reusable kernel stack pool bounded by peak concurrent tasks.
- Automatic reclamation of exited orphan tasks and cancelled or partially constructed processes.
- QEMU lifecycle checks for 50 consecutive program launches on both one and four CPUs, along with shell-fault recovery and daemon startup failures. The local validation recorded zero free-frame drift across both 50-launch runs.

### Fixed

- Correct ext4 block bitmap offsets for first data block, and prevent lossy automatic HTree conversion during linear directory insertion.
- Bound VirtIO completion polling, validate completion identity, and isolate failed devices without reusing DMA buffers still potentially owned by hardware.

- Prevent kernel tasks from retaining a terminated process's page table. Use the active process address space for file mappings and release mapped frames when unmapping.
- Roll back incomplete ELF and stack allocations and reject malformed segment bounds.
- Limit GitHub release notes to the changelog section for the published tag.

## [v0.0.9] - 2026-12-19

This release delivers a self-contained live ISO with init-managed Ring 3 userland, validated in QEMU and on a physical laptop that reaches the `rsh` prompt.

### Added

- Per-task x87/SSE state: `CPUContext` carries a 512-byte, 16-byte-aligned `FxSaveArea` saved and restored with `fxsave64`/`fxrstor64` on every context switch (`task/src/context_switch.rs`), with compile-time assertions pinning the hand-written struct offsets. `hal::cpu::enable_sse()` clears `CR0.EM`, sets `CR0.MP`, and sets `CR4.OSFXSR`/`CR4.OSXMMEXCPT` on the BSP and on every AP.
- `ulib/examples/fputest.rs`: Ring 3 stress program whose parent spawns two workers; each worker writes distinct x87, MMX, and SSE patterns, spins long enough to be preempted, and reports mismatches. Built as a naked `_start` that forwards the entry RSP so `argc` reaches the program intact.
- Multi-device VirtIO block layer: `drivers/src/virtio.rs` replaces the `VIRTIO_BLK` singleton with a table of up to 8 devices; each device claims a slot and gets its own IRQ vector (`VIRTIO_BLK_VECTOR + index`) and ISR status address. `store_global()` now returns the claimed index.
- GPT support (`fs/src/gpt.rs`): validated primary-GPT parsing with signature, revision, header-size, header CRC32, entry-array CRC32, and entry-bound checks. A table failing any check is rejected whole. 11 host unit tests cover the parser and every rejection path.
- `fs::PartitionDev`: an offset `BlockDev` that presents a partition's own sector 0 to filesystem drivers and refuses I/O past the partition end.
- Boot enumerates every disk as `/dev/sda`, `/dev/sdb`, ... and every GPT entry as `/dev/sda1`, `/dev/sda2`, ...; disks without a GPT keep only the whole-disk node.
- B4 and B5 live boot. The kernel validates an ext2 bootstrap, starts disk init and falls back to kshell on failure. Init waits for ext4d, switches roots, verifies policy reload and supervises rsh.
- `make iso` packages the system image as a Limine module. `make run` boots this ISO alone. The legacy `make disk` and `make gptdisk` targets remain available for manual tests.
- QEMU checks for ISO-only boot and optional data disks, corrupted bootstrap files, user faults, mount isolation and shell respawn in `scripts/userland-smoke.py`.
- Guest power control: `SYS_POWER` (96) issues ACPI shutdown (QEMU Q35 S5 via PM1a 0x604) and reboot (FADT reset register) through `kernel/src/power.rs`, gated behind the new `Rights::POWER`. `ulib` exposes `serix_power`/`PowerAction`; rsh gains `shutdown` and `reboot`, and kshell replaces its triple-fault reboot hack with the same path.
- QEMU checks for the clear escape sequence, framebuffer pixels after `clear`, a guest reboot and poweroff in `scripts/userland-smoke.py`.

- Generation-checked file and directory handles, relative lookup, scoped executable grants, table-driven syscall authorization, and argv/envp for spawned programs.
- In-tree Ring 3 `rsh` with external utilities, directory navigation and shell supervision.
- Framebuffer boot diagnostics and fallback panic reporting for hardware without accessible serial logging.
- Read-only ext4 payload and writable optional data mounts, with a kernel recovery shell if bootstrap fails.

### Changed

- Per-CPU current-task tracking: `task::CURRENT_TASKS` (one slot per CPU) replaces the single global `CURRENT_TASK`, and `current_cpu_id()` reads CPUID leaf 1 `EBX[31:24]` instead of `IA32_APIC_BASE`, which holds no APIC id in its low byte — every CPU previously reported id 0 and shared one run queue, one current-task slot, and one TSS stack hook.
- `fs::VirtioBlockDev` is now `VirtioBlockDev::new(index)` instead of a zero-sized singleton, and `virtio_blk()` delegates to `virtio_blk_at(0)`.
- Bootstrap discovery is limited to the ISO module. Optional compatible VirtIO data partitions remain available to init.

### Fixed

- Modern hardware boot hangs: corrected the LAPIC timer mask/unmask register and held scheduler preemption until boot diagnostics completed.
- Logical CPU IDs for SMP scheduling, sparse ext2 reads during ELF loading, and user fault isolation.

- The framebuffer console ignored ANSI control codes, so `clear` left the screen covered. The TTY now tracks escape sequences across writes: `ESC[2J` erases the display, `ESC[H` homes the cursor, and serial receives the same sequence unchanged.
- `SYSRET` returned with the user *data* selector (`CS = 0x23`) because `Star::write` was given the data selector for the CS field. The first return to Ring 3 raised `#GP` with error `0x20`; the frame dump showed `[0x2009cc, 0x23, 0x10246, 0x7fff…, 0x1b]`.
- Spawned tasks had empty c-spaces: `init_stdio` minted the stdio capabilities via `find_task_by_id`, which cannot see a child that has not been enqueued yet, so writes to fds 0-2 returned `EBADF`. It now receives the child's `&tcb.cspace` directly, with `CapabilitySpace::insert_with_generation` and `STDIO_GENERATION = 1` preserving generation validation.
- `kshell` ran with interrupts disabled after the `SYS_EXIT` path switched to it: kernel tasks are resumed by `ret` from `context_switch`, which does not restore RFLAGS, so the shell inherited the syscall path's cleared interrupt flag. The LAPIC timer then stopped on that CPU and every queued task starved behind the shell. It now enables interrupts on entry.
- Serial output could wedge the machine: `serial_read_byte()` held the `SERIAL_PORT` lock in a window where it could be preempted, and the next task to print spun on that lock from the syscall path, where interrupts are off, so nothing could resume the holder. The read and log-replay paths now hold their locks with interrupts disabled.

### Storage and filesystem improvements

- Auto-mount ext4 filesystem at boot: `probe_and_mount()` detects ext4 on `/dev/sda` and mounts at `/mnt` after ext4d daemon is spawned, with RamDir fallback if no filesystem is detected.
- ext4 HTree index creation: `create_htree_index()` allocates dx_root header and leaf block for new directories; `maybe_convert_to_htree()` automatically converts linear directories when entry count reaches 3.
- ext4 HTree hash fix: Replaced djb2 variant with ext4 `hash_name_2()` Jenkins one-at-a-time hash with character-dependent bit rotation and proper mask application.
- JBD2 journal writeback: `commit_transaction()` now writes journal header (magic + block count + sequence), all buffered metadata blocks, and commit record.
- JBD2 crash recovery: `recover()` scans journal for valid transaction sequences and replays committed blocks to original disk locations.
- Journal integration in all mutating IPC handlers: MSG_MKDIR, MSG_CREATE, MSG_UNLINK, and MSG_RMDIR now begin transactions, buffer modified inodes, and commit on completion.
- ext4d journal recovery at startup: Daemon calls `journal.recover()` after reading journal superblock.

### Changed

- Mount ext4 at `/mnt` instead of `/` to preserve embedded ELF files (ext4d, policyd) on RamDir for process spawning.
- `/mnt/` directory created during VFS initialization as auto-mount target.
- Fixed `parse_dx_root` and `parse_dx_node`: `info_len` is 1 byte (not 2), corrected field offsets.
- Fixed `parse_dx_node`: `info_len` is 1 byte (not 2), corrected field offsets.

### Fixed

- `hash_name()`: Now uses correct ext4 hash algorithm matching fs/namei.c from Linux kernel.

## [v0.0.8] - 2026-11-04

This release summarizes changes since v0.0.6; it includes the contents of the previously published v0.0.7 release.

### Added

- Kernel-space TTY shell and expanded process, file, and filesystem syscall support.
- SMP startup and per-CPU scheduler queues, weighted fair scheduling, priority inheritance, and TSS kernel-stack switching.
- IPC notification ports and register-mediated fast-path message delivery.
- Ext4 HTree directory lookup, formatting, JBD2 journal support, and stricter directory handling.
- Unified page cache, deferred writeback, demand paging, copy-on-write, and file-backed `mmap` support.
- Per-task capability spaces, generation-checked references, syscall authorization, revocation, delegation, and capability audit logging.
- Ring 3 policy daemon with TOML policy loading and hot reload, integrated through the LES bridge.

### Changed

- Reworked VFS mounts and path canonicalization, and split kernel startup into subsystem initialization modules.
- Migrated userspace syscall wrappers and filesystem services to capability-referenced APIs.
- Updated build configuration and project documentation for the expanded kernel and userspace architecture.

### Fixed

- Corrected SMP per-CPU state setup, APIC handling, and GS-base invariants during syscall/context-switch paths.
- Fixed an audit-ring-related boot crash and preserved capability slot ordering.
- Fixed ext4 HTree hash selection and zero-link-count handling during directory removal.
- Preserved IPC direct-delivery ordering and corrected several filesystem, build, and boot issues.

