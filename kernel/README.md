# Kernel crate

> Current implementation: Serix v0.1.0 · 2026-12-19 · `dev`

## Responsibility and source map

The kernel binary owns Ring 0 startup, the native syscall ABI, task creation, descriptor bookkeeping and service orchestration. It is linked with `kernel/linker.ld`. The live userland enters through init from the ISO payload rather than an embedded shell.

| Module | Role |
|---|---|
| `main.rs` | Limine requests, version, ordered initialization, panic and boot diagnostics |
| `init/{memory,acpi,drivers,graphics,filesystem}.rs` | Frame allocator, platform discovery, device enumeration, console and VFS |
| `init/{scheduler,process,smp,cpu}.rs` | Boot IPC ports, payload discovery, AP setup, timer and keyboard setup |
| `gdt.rs` | GDT/TSS, per-CPU state, syscall stack, task switch hook |
| `syscall.rs` | 35 v0.1.0 native syscalls; 36 in development, centralized authorization, user pointer/argument checking, exit/wait |
| `process.rs` | ELF loading, argument construction, scoped grants, staged rsh, teardown and orphan cleanup |
| `fd.rs`, `pipe.rs`, `stdio.rs` | Generation-bound file/dir handles, duplicate cursors, pipe endpoints and console I/O |
| `les_bridge.rs`, `procfs.rs` | Path policy and capability audit exposure |
| `kshell.rs`, `power.rs` | Recovery console and supported ACPI power transitions |

## Execution and validation

`make kernel` builds the kernel; `make iso data` builds the complete portable ISO and optional data fixture. See [boot process](../docs/BOOT_PROCESS.md), [native API](../docs/KERNEL_API.md), and [userland](../docs/USERLAND.md). Initial startup pauses preemption while APs and framebuffer diagnostics run. The switch hook updates TSS and syscall stacks. Only the four process calls EXIT/YIELD/GETPID/GETPPID have no capability input. Other calls are checked against the dispatch table. Exit records a zombie, and waiting or local orphan cleanup runs on an inactive address space and stack. A fatal supervisor fault is reported; supported user exceptions exit the process.

```sh
make iso data
scripts/boot-smoke.sh
python3 scripts/userland-smoke.py
make run-gdb
```

The debug ISO uses the debug kernel binary and disables KASLR. Recovery kshell is available after bootstrap or init failure. It has separate Ring 0 command implementations. Descriptor inheritance, general service restart, SMP migration, and broader hardware drivers remain follow-up work.
