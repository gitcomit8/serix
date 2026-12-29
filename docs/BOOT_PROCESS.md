# Serix Kernel Boot Process

> Current implementation: Serix v0.1.0 · 2026-12-19 · `dev`

## Build and firmware

`make iso` compiles the kernel and user programs with the appropriate linker scripts, builds a 96 MiB GPT payload using `mke2fs -d`, places it in the ISO, and installs Limine v10.x BIOS/UEFI boot files. `make run` boots the ISO alone. See [payload layout](../payload/README.md) for exact sectors and [build instructions](../README.md#build-and-run).

```text
BIOS / UEFI → Limine → kernel `_start` → ext2 bootstrap → Ring 3 init
                                  ↓ failure               ↓
                               kshell              ext4d → ext4 root
                                                          → policyd → rsh
```

Limine supplies the kernel image, memory map, HHDM offset, framebuffer if available, MP response, RSDP, and payload module. The HHDM offset is obtained from the response. Neither kernel startup nor userspace depends on a separate VirtIO payload disk.

## BSP initialization order

The implementation is [`kernel/src/main.rs`](../kernel/src/main.rs) and the `kernel/src/init/` modules.

| Order | Source and action | Required invariant |
|---|---|---|
| 1 | Serial, GDT/TSS, switch hook, BSP per-CPU state and SSE | Early serial output, valid Ring 0 and Ring 3 selectors, stack hooks before task dispatch. |
| 2 | Local APIC, configure BSP logical CPU ID, timer/IPI/keyboard handler registration, load IDT | Interrupt handlers installed before enabling interrupts. |
| 3 | Enable interrupts and executor setup | Timer scheduling waits for later SMP setup. |
| 4 | `init_memory`: HHDM, boot frame pool, kernel heap, LAPIC/I/O APIC MMIO | Heap before allocations, MMIO mapped before access through its configured virtual base. |
| 5 | ACPI discovery and capability audit initialization | Parse platform tables and initialize audit before capability use. |
| 6 | `init_graphics`: validate framebuffer geometry and initialize TTY | Serial remains available if framebuffer is missing or invalid. |
| 7 | `driver_init`: PCI scan, VirtIO negotiation, global page allocator, SLUB and queues | Queue and DMA allocations after allocator setup. |
| 8 | `init_filesystem`: VFS mounts, page-cache setup and device nodes | Preserve RAM mounts through root replacement. |
| 9 | `init_scheduler`: syscall setup, run queue, shared stack mapping, boot IPC ports, payload discovery and enqueue init | Init is the single normal boot process. |
| 10 | `init_smp`: suspend scheduling, set up timer and start APs via Limine MP | AP timers masked during their initialization, logical CPU IDs independent of hardware APIC IDs. |
| 11 | Native USB and i8042 setup, framebuffer diagnostics and timer heartbeat, then resume scheduling | Timer may tick, but the BSP does not switch away until diagnostics finish. |
| 12 | Idle loop | Timer-driven scheduling enters userspace. Orphan cleanup runs on safe local execution paths. |

The v0.0.9 fix corrected LAPIC LVT timer mask/unmask register offset (`0x320`) and moved the scheduling pause before timer startup. Do not reintroduce the window between timer initialization and the final boot diagnostics.

## Payload discovery and process entry

`kernel/src/init/scheduler.rs::boot_payload()` checks the Limine module partitions for an ext2 volume with `/SERIX.MRK` and valid ELF magic at `/system/services/init` and `/system/services/ext4d`. Rejected candidates are dropped. A failed spawn restores the previous root. Three attempts are made before recovery. Other compatible GPT ext4 partitions are passed to init as optional data candidates.

`kernel/src/process.rs` reads the complete ELF, creates an isolated PML4, maps PT_LOAD segments and a 16 KiB user stack, copies `argc`, `argv`, and `envp`, creates a 1 MiB kernel stack and a `TaskCB`, installs capabilities and enqueues the task. The first scheduling entry uses `user_entry_trampoline` and `iretq`. Later syscalls enter with `SYSCALL` and return with `SYSRET`. User faults are routed to process exit. Kernel faults invoke fatal diagnostics.

## Init ownership

The init program is [`ulib/examples/init.rs`](../ulib/examples/init.rs).

1. Start `/system/services/ext4d` with the read-only payload partition and optional data partition. Wait for IPC readiness.
2. Mount `/dev/live2` read-only at `/` using `SYS_MOUNT`.
3. Start `/system/services/policyd`, read and load the policy from the payload, verify readiness/rules.
4. Mount a compatible separate ext4 data partition at `/mnt` when present.
5. Open `/bin` and `/usr/bin` with executable-directory rights, stage `/usr/bin/rsh`, grant both directories, then publish the child to the scheduler.
6. Wait, report exit status and restart the shell. Initialization failure exits init and starts the recovery shell.

The kernel recovery shell is not used on a successful normal boot. It remains a separate Ring 0 console for diagnosis. Daemon restarts after a running service fails are a future service-lifecycle improvement.

## AP startup and timer

APs enter through Limine MP callbacks in `kernel/src/init/cpu.rs`. Each checks the selected APIC mode, enables SSE, masks its local timer, waits for BSP readiness, loads its own GDT and TSS, initializes its per-CPU data, stack and scheduler slot, loads the shared IDT, enables interrupts, unmasks its timer and publishes readiness. The BSP configures logical IDs and acknowledges online CPUs through `apic::ipi`. The configured limit is 16 CPU slots. The supported QEMU acceptance uses one and four CPUs. General scheduling migration is future work.

## Debugging and acceptance

```sh
make iso data
scripts/boot-smoke.sh serix.iso boot-smoke.log 120
python3 scripts/userland-smoke.py
qemu-system-x86_64 -machine q35,accel=tcg -cpu max -m 4G -smp 4 -cdrom serix.iso -serial stdio -d int,cpu_reset -no-reboot
make run-gdb
```

For GDB connect to `localhost:1234` with `target/x86_64-unknown-none/debug/kernel`. The GDB ISO disables KASLR. Boot checkpoints include `Phase 1 complete`, `VFS: mount table initialized`, `[boot] /dev/live1 /SERIX.MRK`, `[boot] /system/services/init pid=`, `[init] ext4d ready`, `[SYS_MOUNT] /dev/live2 -> / (read-only)`, `[init] policy applied`, and `rsh> `. Recovery checks intentionally remove or corrupt the module/bootstrap files and verify `recovery kshell ready`.

After the timer starts, xHCI controller ownership and USB keyboard setup run before i8042 configuration. ACPI-described IRQ1 routing and a polling fallback support legacy keyboards. Boot diagnostics also report USB and PS/2 status, raw LAPIC tick advancement, queue state and APIC register values on the framebuffer. The fatal panic path renders a fallback report directly to a validated framebuffer when the normal console is locked. On a real machine without serial access, photograph the final framebuffer checkpoints and record hardware and firmware details.

v0.1.0 passed BIOS/UEFI QEMU, both feature PR CI runs, the full userland matrix, and 50 launches on each of one and four CPUs. The preceding v0.0.9 release was reported booting to `rsh` on a physical laptop. See [reclamation evidence](USERLAND.md#b12--lifecycle-and-reclamation).
