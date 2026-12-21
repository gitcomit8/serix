# Interrupt Handling in Serix (x86_64)

> Current implementation: Serix v0.1.0 · 2026-12-19 · `dev`

## Controller and vector ownership

The kernel uses the local APIC and I/O APIC. It disables the legacy PIC, selects xAPIC or x2APIC according to the boot CPU, and requires APs to adopt the same mode. The APIC crate abstracts register reads/writes and fixed IPI delivery. ACPI MADT parsing discovers topology; logical scheduler IDs are mapped to hardware APIC IDs through the IPI mailbox configuration. Full platform interrupt routing beyond the tested configurations remains future work.

| Vector | Handler/owner |
|---|---|
| 0–31 | Architectural CPU exceptions; handlers for divide error, invalid opcode, page fault, double fault, GPF, invalid TSS, segment not present, stack fault |
| 33 | PS/2 keyboard IRQ handler in `kernel/src/init/cpu.rs` |
| 34–41 | Up to eight VirtIO-blk devices, registered for exposed interrupt lines |
| 49 (`0x31`) | LAPIC periodic timer |
| `0xF0` | TLB shootdown mailbox |
| `0xF1` | Scheduler kick mailbox |
| `0xF2` | Panic stop mailbox |

The IDT uses `extern "x86-interrupt"` handlers. `idt::register_interrupt_handler(vector, handler)` installs simple IRQ handlers, and `idt::init_idt()` loads the table. Error-code exceptions use their own signatures in `idt/src/lib.rs`. Register handlers and initialize the IDT before enabling interrupts or the relevant sources. A TSS IST stack is configured by GDT setup, but the current double-fault gate has not been verified to use it independently on every CPU.

## IRQ behavior

The keyboard handler drains validated i8042 data bytes under a controller lock and acknowledges APIC. The same driver polls as a fallback. ACPI MADT IRQ1 overrides select the I/O APIC pin, polarity and trigger mode, targeting the actual BSP APIC ID. USB keyboards use xHCI polled events. Both feed the input queue for standard input and recovery shell. The VirtIO driver assigns per-device vectors and reads the device ISR status to acknowledge the source. I/O also polls the used ring. The completion flag is shared, so concurrent independent disk completions remain a limitation. External interrupt handlers send EOI before returning; the timer must acknowledge before switching to another task, since its suspended handler can resume much later.

The LAPIC timer uses vector 49, divider `0x3` (divide by 16), initial count 100,000, and periodic mode. About 625 Hz is an observed configuration estimate, not a calibrated invariant across hardware. `timer::ticks()` returns the atomic tick count. `TIME_SLICE_TICKS=10` gates calls to `task::schedule()`. Global scheduling pause suppresses context switches without stopping ticks.

## Boot and modern hardware

The BSP registers timer/keyboard/IPI handlers, loads the IDT, then enables interrupts. After ACPI discovery and the timer startup, native USB ownership handoff precedes i8042 scanning setup with local interrupts masked. The scheduler is initialized before LAPIC periodic scheduling. `init_smp()` pauses switching before timer startup. APs mask the actual LVT timer register (`0x320`), initialize per-CPU data and run queue and unmask when ready. BSP runs the framebuffer heartbeat diagnostics and resumes scheduling only at the final idle loop. This sequencing and LVT offset were fixed after a real laptop boot hang in v0.0.9.

For details about CPUID, APIC register access or architectural bit encodings, use the existing x86 hardware-reference workflow described in [CLAUDE.md](../CLAUDE.md) when available. Do not derive hardware masks from an approximate timer frequency.

## User exceptions and recovery

The page fault handler reads the fault address and attempts VMA demand loading when a valid region exists. User-mode invalid opcode, divide error, page fault and other supported exceptions route through `task::USER_FAULT_HOOK` into process exit. The parent receives an exit status and reaps inactive resources. Init restarts rsh after a fault. Supervisor-mode exceptions or unhandled conditions produce fatal kernel diagnostics. IRQ acknowledgment does not apply to synchronous CPU exceptions.

## IPI mailboxes

`apic::ipi::configure_cpu` associates a logical slot with a hardware APIC ID. `set_cpu_online` records readiness. `shootdown(logical_cpus, address, timeout_spins)` sends a bounded request and requires sequence acknowledgment; callers must not reclaim shared frames on failure. `scheduler_kick` posts a pending hint. The mailbox implementation does not imply a complete migration or VM shootdown policy. `PANIC_STOP_VECTOR` is registered for stopping peers in fatal paths. The existing private user lifecycle reclaims a task only after it switches away on its local CPU.

## Tests

- QEMU `-d int,cpu_reset -no-reboot` for interrupt/reset traces.
- `scripts/boot-smoke.sh` checks successful boot and scans for fatal exceptions.
- `scripts/userland-smoke.py` checks keyboard navigation, shell/daemon faults, and process reaping on one and four CPU configurations.
- [Phase 7 testing](PHASE_7_TESTING.md) covers hardware inventory and ACPI parser checks.
