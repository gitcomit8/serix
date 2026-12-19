# Hardware abstraction crate

> Current implementation: Serix v0.1.0 · 2026-12-19 · `dev`

See [HAL API](../docs/HAL_API.md) for exact signatures, safety contracts and examples.

- `cpu.rs`: HLT, local interrupt enable/disable and SSE enable on each CPU.
- `io.rs`: unsafe `inb/outb`, `inw/outw`, `inl/outl` port transfers.
- `serial.rs`: COM1 initialization, interrupt-safe global formatting, nonblocking serial input and recent-log retrieval for diagnostics.
- `topology.rs`: CPUID leaf 0x1A classification with explicit unsupported/unknown state.

Initialize serial before other boot diagnostics. Do not enable interrupts before IDT installation. Port I/O must use the device's documented width and valid port. HAL is a Ring 0 component; use authorized userspace interfaces for ordinary programs. The APIC and PCI code lives in separate crates.
