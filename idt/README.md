# Interrupt descriptor table crate

> Current implementation: Serix v0.1.0 · 2026-12-19 · `dev`

`idt/src/lib.rs` installs the exception handlers and accepts custom simple IRQ handlers through `register_interrupt_handler(vector, extern "x86-interrupt" fn(InterruptStackFrame))`. `init_idt()` loads the shared table. Exception handlers with error codes use separate function signatures. GDT and TSS initialization is owned by the kernel.

User faults are routed through `task::USER_FAULT_HOOK`, and the page-fault path attempts valid per-task VMA demand loading before treating the fault as fatal. Kernel faults print diagnostics and halt. Hardware IRQ handlers belong to APIC, kernel keyboard and driver code; they must signal EOI as appropriate. Initial handler registration precedes interrupt enablement.

See [interrupt handling](../docs/INTERRUPT_HANDLING.md) for assignments, error behavior and tests. The v0.1.0 smoke probe injects invalid opcodes into the shell and daemon to exercise user isolation and recovery.
