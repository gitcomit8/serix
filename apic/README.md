# APIC crate

> Current implementation: Serix v0.1.0 · 2026-12-19 · `dev`

The APIC crate manages local APIC register access in xAPIC and x2APIC modes, the I/O APIC, periodic timer and IPI mailboxes. The [interrupt reference](../docs/INTERRUPT_HANDLING.md) lists vector ownership and ordering.

| Module | APIs |
|---|---|
| `lib.rs` | `set_bases`, `lapic_read/write`, `x2apic_enabled`, `enable`, `enable_current_cpu`, `disable_pic`, `set_timer`, `send_eoi`, `send_ipi` |
| `ioapic.rs` | `set_base`, `init_ioapic`, `map_irq` |
| `timer.rs` | `register_handler`, `init_hardware`, `mask_timer`, `unmask_timer`, `pause_scheduling`, `resume_scheduling`, `ticks` |
| `smp.rs` | AP readiness, hardware APIC ID lookup, legacy startup helpers (normal boot uses Limine MP) |
| `ipi.rs` | `configure_cpu`, `set_cpu_online`, `current_logical_id`, `shootdown`, `scheduler_kick`, `take_scheduler_kick` |

Timer vector is 49; divider is 16 and initial count 100,000. Ticks are counted atomically. The timer sends EOI before scheduling every ten ticks. LVT timer mask/unmask uses offset `0x320`. Preemption is held until BSP diagnostics finish. APs mask the local timer while initializing. The I/O APIC routes keyboard IRQ and device interrupts. APIC IDs are distinct from logical CPU slots (maximum 16).

IPI requests use sequence and acknowledgment mailboxes. On delivery or acknowledgment failure the initiating caller must retain affected frames. General TLB reclamation for shared mappings and task migration still require integrated policy. `make run-debug`, the QEMU smoke matrix and [Platform testing](../docs/PLATFORM_TESTING.md) exercise current paths.
