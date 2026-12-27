# ACPI parser crate

> Current implementation: Serix v0.1.0 · 2026-12-19 · `dev`

The no-std parser implements RSDP and SDT validation and selected MADT, FADT and DMAR decoding. `Rsdp`, `Sdt`, `PlatformTopology`, `Cpu`, `IoApic`, `IrqOverride`, `DmarUnit`, `GenericAddress` and `Fadt` expose parsed information. The parser checks checksums and bounded table entries before decoding. `parse_dmar` reports remapping units; `parse_fadt` reports reset and sleep-control data.

The kernel receives the RSDP from Limine and validates mapped physical ranges in `kernel/src/init/acpi.rs`. AP startup uses Limine MP; MADT topology is logged. FADT reset data feeds `kernel/src/power.rs` and QEMU Q35 shutdown; general AML sleep-state evaluation is future work. DMAR parsing does not enable DMA isolation. The parser supports up to 256 topology records whereas the scheduler currently configures 16 logical CPU slots.

Run the [platform tests](../docs/PLATFORM_TESTING.md) for host parser tests and QEMU discovery. See [interrupt handling](../docs/INTERRUPT_HANDLING.md).
