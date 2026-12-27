# Serix Kernel Architecture

> Current implementation: Serix v0.1.0 · 2026-12-19 · `dev`

## Overview

Serix is a `#![no_std]` Rust x86_64 hybrid kernel. The v0.1.0 Live Userspace CLI is a self-contained BIOS/UEFI ISO that starts a native Ring 3 shell. The v0.0.9 ISO reached `rsh` on a physical laptop. v0.1.0 passed local BIOS/UEFI QEMU, CI and lifecycle tests. Physical hardware qualification for v0.1.0 remains open.

```mermaid
flowchart TB
    subgraph U[Ring 3 user address spaces]
        Init[init]
        Shell[rsh and utilities]
        E[ext4d]
        P[policyd]
    end
    subgraph K[Ring 0 kernel]
        ABI[Syscall dispatcher and capability store]
        S[Scheduler and memory manager]
        IPC[IPC router]
        V[VFS and ext4 proxy]
        D[VirtIO block, PCI, APIC, console]
    end
    Init --> ABI
    Shell --> ABI
    E <--> IPC
    P <--> IPC
    ABI --> S
    ABI --> V
    ABI --> IPC
    V <--> IPC
    V --> D
    D --> HW[Hardware and Limine payload]
```

## Boot and services

Limine delivers the kernel, framebuffer, memory map, HHDM offset, MP information and the 96 MiB GPT system module. The kernel exposes `/dev/live`, validates the ext2 bootstrap marker and launches `/sbin/init`. Init starts `ext4d`, waits for its reply, mounts `/dev/live2` read-only at `/`, starts `policyd`, applies `/etc/serix/policy.toml`, optionally mounts a separate ext4 data partition selected by `serix.data=/dev/...` on the Limine command line at `/mnt`, and supervises `/usr/bin/rsh`. Init restarts rsh after exit or a user exception. Bootstrap failure takes a bounded retry path to Ring 0 `kshell`. A daemon failure during startup or loss of ext4d at runtime is diagnosed and init exits into recovery. General daemon restart and service dependency recovery remain future work.

The [boot process](BOOT_PROCESS.md) and [userland contract](USERLAND.md) define the exact sequence, disk layout, and acceptance evidence.

## Kernel subsystems

| Subsystem | Source | Current contract |
|---|---|---|
| Hardware discovery | `acpi`, `drivers/src/pci.rs` | Decode ACPI MADT/FADT/DMAR, enumerate PCI and inspect BAR/MSI-X metadata. Generic polled NVMe and xHCI drivers use standard PCI/ACPI configuration. |
| Interrupts | `idt`, `apic`, `hal` | IDT exceptions, xAPIC/x2APIC access, I/O APIC routing, LAPIC timer and acknowledged IPI mailboxes. |
| Memory | `memory`, `loader`, `kernel/src/process.rs` | Boot frame reuse, fixed kernel heap, shared high-half mappings, user PML4 per static ELF, stack recycling and teardown. |
| Scheduler | `task` | Local run queues, logical CPU IDs, WFQ, blocking and preemption, eager x87/SSE state. General task migration remains unvalidated. |
| Syscalls | `kernel/src/syscall.rs`, `capability/src/dispatch.rs`, `ulib` | 35 Serix-native calls in v0.1.0, 36 in development, four unprotected process calls, all others gated by capability metadata. |
| Security | `capability`, `kernel/src/les_bridge.rs`, `fs/src/policy.rs`, `policyd` | Per-task C-spaces, generation validation, rights checks, delegation, revocation and audit records. LES is Least-Elevated Security, a path-policy bridge. |
| IPC | `ipc`, `ipc_types` | Bounded port queues, notification bitmasks, blocking receive and kernel-only send path. |
| Storage | `drivers`, `fs`, `vfs`, `ext4d` | Multi-device VirtIO and polled NVMe, GPT partitions with backup recovery, ext2 bootstrap, read-only ext4 payload and cmdline-selected writable ext4 data. FAT32 implementation also exists. |
| Console | `graphics`, `keyboard`, `drivers/src/xhci.rs`, `kernel/src/stdio.rs` | 32-bpp framebuffer TTY, PS/2 and polled USB HID keyboard input, serial mirroring and panic fallback. |

## Address spaces and process lifecycle

Each user task owns a lower-half page-table hierarchy with static ELF mappings, stack, and optional VMAs. The upper half is shared with the kernel. Kernel tasks execute using the permanent kernel root. The boot frame pool contains at most 65,536 4 KiB frames. At exit the kernel closes descriptors, stores the exit status and switches off the dying stack. Waiting or orphan reaping releases owned user frames and lower-half page tables, and returns process stacks to a mapped pool. This keeps physical-frame usage bounded by active processes and peak stack concurrency. General shared-frame accounting and returning idle stack frames to the physical pool are pending. See [memory layout](MEMORY_LAYOUT.md).

The scheduler uses `CURRENT_TASKS` and a run queue per logical CPU, with a configured maximum of 16. The boot path creates a placeholder and queues init on the BSP. AP callbacks initialize their own data and idle loops. Current QEMU acceptance covers one and four CPUs, with v0.0.9 laptop boot reported separately. Context switch saves callee-saved GPRs, stack, return address, CR3 and 512-byte FXSAVE state. The switch hook updates the kernel stack used by TSS and syscall entry. Full RFLAGS and generalized migration semantics are future work.

## Security and native ABI

The `SYSCALL` entry switches onto the task's kernel stack and dispatches native Serix numbers. Protected calls supply a capability slot and generation, and the dispatcher resolves rights and object identity before invoking an operation. A numeric port ID or file descriptor alone is insufficient to authorize a userspace operation. Open and duplicate return positive opaque tokens; stale generations are rejected. Init receives narrowly assigned service authority and delegates two executable directories to rsh. Ordinary children receive root lookup and standard streams. Development spawn requests can explicitly map three streams and up to 16 non-stdio descriptors or closes with independent capability records, shared open-file offsets and child tokens. Filesystem access is additionally mediated by LES policy; unmatched snapshot rules currently default to allow. The policy model and audit infrastructure are experimental rather than production security guarantees.

See [kernel API](KERNEL_API.md) and [userland ABI](USERLAND.md) for arguments and rights. The Linux syscall ABI, POSIX compatibility layer, dynamic linker, `fork`, `execve`, signals and threading are future work.

## Storage and persistence

VirtIO-blk and polled NVMe run in Ring 0 and provide block devices to the filesystem registry. NVMe uses owned contiguous DMA regions and bounded completion; VirtIO and NVMe can coexist with independent completions. The GPT parser validates primary and backup headers, entry-array CRCs, bounds and overlap, and partitions expose bounded relative sector offsets. On live boot the kernel mounts ext2 from the module, then init switches to a read-only ext4 root served by ext4d. Independent RAM mounts for `/dev`, `/proc`, `/tmp`, `/root` and `/mnt` survive the root replacement. The system ISO is never a writable root. An optional ext4 data disk is mounted at `/mnt` only when explicitly selected with `serix.data=/dev/...`. The live fixture uses journal-free ext4. For data disks, ext4d permits journal-free writes and [bounded internal JBD2 replay](../ext4d/README.md#recovery-on-the-optional-data-partition) followed by read-only access. VirtIO-blk negotiates write-through and NVMe flushes writes before completion. Full journal recovery, physical hardware qualification and unified cache writeback remain outstanding.

## Workspace

The workspace has 22 members. Ring 0 libraries are `acpi`, `apic`, `capability`, `drivers`, `fs`, `graphics`, `hal`, `idt`, `ipc`, `ipc_types`, `keyboard`, `loader`, `memory`, `task`, `util`, `vfs`, and `kernel`. Ring 3 artifacts use `ulib`, `fs/user`, `ext4d`, `policyd`, and `rsh`; `fs/user` shares filesystem sources with a separate feature set. The actual member list is authoritative in [`Cargo.toml`](../Cargo.toml).

## Next work

The [roadmap](ROADMAP.md) tracks remaining work: deep ext4 extent truncation, runtime hardlinks, journal/HTree validation, physical NVMe/USB qualification, USB hubs and other HID classes. General Linux compatibility and a desktop are long-term goals in the [vision](../VISION.md).
