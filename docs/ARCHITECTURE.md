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
        D[VirtIO block and Ethernet, PCI, APIC, console]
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

Limine delivers the kernel, framebuffer, memory map, HHDM offset, MP information and the 96 MiB GPT system module. The kernel exposes `/dev/live`, validates the ext2 bootstrap marker and launches `/system/services/init`. Init starts `ext4d`, waits for its reply, mounts `/dev/live2` read-only at `/`, starts `policyd`, applies `/etc/serix/policy.toml`, optionally mounts a separate ext4 data partition at `/mnt`, and supervises `/usr/bin/rsh`. Init restarts rsh after exit or a user exception. Bootstrap failure takes a bounded retry path to Ring 0 `kshell`. Init replaces a confirmed dead policyd once per boot. It drains both policy queues
and requires a fresh successful reload. A second failure, an unresponsive live peer
during startup or loss of ext4d leads to recovery.

The [boot process](BOOT_PROCESS.md) and [userland contract](USERLAND.md) define the exact sequence, disk layout, and acceptance evidence.

## Kernel subsystems

| Subsystem | Source | Current contract |
|---|---|---|
| Hardware discovery | `acpi`, `drivers/src/pci.rs` | Decode ACPI MADT/FADT/DMAR, enumerate PCI and inspect BAR/MSI-X metadata. Polled NVMe supports 512-byte and 4 KiB LBAs. The xHCI driver initializes controllers and directly attached USB 2.x HID boot keyboards with polled transfer events. |
| Interrupts | `idt`, `apic`, `hal` | IDT exceptions, xAPIC/x2APIC access, I/O APIC routing, LAPIC timer and acknowledged IPI mailboxes. |
| Memory | `memory`, `loader`, `kernel/src/process.rs` | Boot frame reuse, fixed kernel heap, shared high-half mappings, user PML4 per static ELF, stack recycling and teardown. |
| Scheduler | `task` | Local run queues, logical CPU IDs, WFQ, blocking and preemption, eager x87/SSE state. General task migration remains unvalidated. |
| Syscalls | `kernel/src/syscall.rs`, `capability/src/dispatch.rs`, `ulib` | 35 Serix-native calls in v0.1.0, 48 in development. Seven calls operate without a capability. The other 41 validate authority. |
| Security | `capability`, `kernel/src/les_bridge.rs`, `fs/src/policy.rs`, `policyd` | Per-task C-spaces, generation validation, rights checks, delegation, revocation and audit records. LES is Least-Elevated Security, a path-policy bridge. |
| IPC | `ipc`, `ipc_types` | Bounded port queues, notification bitmasks, blocking receive and kernel-only send path. |
| Storage | `drivers`, `fs`, `vfs`, `ext4d` | Multi-device VirtIO, GPT partitions, ext2 bootstrap, read-only ext4 payload and optional writable ext4 data. FAT32 implementation also exists. |
| Console | `graphics`, `keyboard`, `kernel/src/stdio.rs` | 32-bpp framebuffer TTY, PS/2 and native USB boot keyboard input, serial mirroring and panic fallback. |

## Address spaces and process lifecycle

Each user task owns a lower-half page-table hierarchy with static ELF mappings, stack, and optional VMAs. The upper half is shared with the kernel. Kernel tasks execute using the permanent kernel root. The boot frame pool contains at most 65,536 4 KiB frames. At exit the kernel closes descriptors, stores the exit status and switches off the dying stack. Waiting or orphan reaping releases owned user frames and lower-half page tables, and returns process stacks to a mapped pool. This keeps physical-frame usage bounded by active processes and peak stack concurrency. An explicitly shared fork image page carries one reference per address space.
The allocator records only multiply owned leaves. Failed fork and final teardown
release the same references. Ordinary fork still copies the lower half. Returning
idle stack frames to the physical pool remains pending. See [memory layout](MEMORY_LAYOUT.md).

The [reliability tests](ROADMAP.md#reliability-results-2026-12-29) exercise a kernel
worker on two APs. The previous CPU saves the context and switches back to its idle
stack before another CPU may resume the worker. Normal user workloads remain local.
Each CPU accounts its own timer quantum. The BSP supplies monotonic user ticks.

The final owner of a cloned image releases the lower half after switch-away. The
test build requires remote flush acknowledgements before returning those frames.
Reaping drops dynamic ports owned by the task and preserves bootstrap service ports.
Serial samples report reserved stack space, cached stacks, file descriptors, free
frames and outstanding NVMe and VirtIO block commands. A timed-out NVMe read may
resume on a fresh read after a matching successful completion. Other uncertain
commands retain their DMA buffers.

The scheduler uses `CURRENT_TASKS` and a run queue per logical CPU, with a configured maximum of 16. The boot path creates a placeholder and queues init on the BSP. Each AP loads a local GDT and TSS, loads the shared IDT and initializes its own run queue. Current QEMU acceptance covers one and four CPUs, with v0.0.9 laptop boot reported separately. Context switch saves callee-saved GPRs, stack, return address, CR3 and 512-byte FXSAVE state. The switch hook updates the kernel stack used by TSS and syscall entry. Full RFLAGS and generalized migration semantics are future work.

## Security and native ABI

The `SYSCALL` entry switches onto the task's kernel stack and dispatches native Serix numbers. Protected calls supply a capability slot and generation, and the dispatcher resolves rights and object identity before invoking an operation. A numeric port ID or file descriptor alone is insufficient to authorize a userspace operation. Open and duplicate return positive opaque tokens; stale generations are rejected. Init receives narrowly assigned service authority and delegates two executable directories to rsh. Ordinary children receive root lookup and standard streams. Development spawn requests can explicitly map three streams and up to 16 additional descriptors with independent attenuated capability records and shared open-file offsets. Filesystem access is additionally mediated by LES policy; unmatched snapshot rules currently default to allow. The policy model and audit infrastructure are experimental rather than production security guarantees.

See [kernel API](KERNEL_API.md) and [userland ABI](USERLAND.md) for arguments and rights. The Linux syscall ABI, POSIX compatibility layer, dynamic linker, `fork`, `execve`, signals and threading are future work.

## Ethernet on dev

The first modern VirtIO network device (PCI 1af4:1041) uses a polled Ring 0 driver.
PCI discovery maps common, notification and MAC registers before allocator handoff.
After SLUB initialization, RX and TX each use an eight-entry split queue with one
outstanding DMA page. Each page stays allocated for the boot. The driver negotiates
modern framing and a device MAC without offloads. It strips the 12-byte VirtIO header
on receive. Only the test build sends a boot probe. The optional link status
register reports carrier loss. The kernel invalidates sockets and resets DHCP on
observed loss. PCI discovery also records controller IDs in `/proc/serix/network`.

A single in-kernel smoltcp interface polls on authorized socket calls. The network
capability grants IPv4 access. The caller task owns each socket. The ACPI PM timer
supplies monotonic time independently of the separately authorized wall clock.
Ring 3 handles DNS and SNTP in ulib, and TLS, SSH and Git in netclient.
Account-enabled images run a session with a private home directory capability.
The optional offline installer checks a signed module before writing an empty
VirtIO partition. The normal kernel does not install updates. See the [M5 test record](M5.md).

## Storage and persistence

VirtIO-blk runs in Ring 0 and provides block devices to the filesystem registry. The GPT parser validates the primary header and entry-array CRCs, and partitions expose bounded relative sector offsets. On live boot the kernel mounts ext2 from the module, then init switches to a read-only ext4 root served by ext4d. Independent RAM mounts for `/dev`, `/proc`, `/tmp`, `/root` and `/mnt` survive the root replacement. The system ISO is never a writable root. An optional ext4 data disk provides persistence at `/mnt`. The live fixture uses journal-free ext4. A journal-free GPT partition named
`serix-data` enables automatic provisioning of home and temporary storage. Fresh data images also reserve
a partition tail for ext4d's per-request redo log. Recovery precedes mounting.
See the [transaction format and durability limits](../ext4d/README.md#transactional-data-partitions).
The boot option `serix.data=/dev/...` overrides selection. Explicitly selected journaled
data uses [bounded recovery](../ext4d/README.md) and mounts read-only. Full journal recovery, concurrent multi-disk completion, overlap checks, and unified cache writeback remain outstanding.

## Workspace

The workspace has 22 members. Ring 0 libraries are `acpi`, `apic`, `capability`, `drivers`, `fs`, `graphics`, `hal`, `idt`, `ipc`, `ipc_types`, `keyboard`, `loader`, `memory`, `task`, `util`, `vfs`, and `kernel`. Ring 3 artifacts use `ulib`, `fs/user`, `ext4d`, `policyd`, and `rsh`; `fs/user` shares filesystem sources with a separate feature set. The actual member list is authoritative in [`Cargo.toml`](../Cargo.toml). The default ISO builds the external rsh repository against the current `ulib`; the workspace rsh is a compatibility build.

## Next work

The [roadmap](ROADMAP.md) now prioritizes bare-metal keyboard input (USB/xHCI and HID, and laptop input diagnostics), followed by persistent storage (NVMe and reliable ext4). General Linux compatibility and a desktop are long-term goals in the [vision](../VISION.md).
