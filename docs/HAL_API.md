# Hardware Abstraction Layer API

> Current implementation: Serix v0.1.0 · 2026-12-19 · `dev`

The HAL crate wraps low-level CPU, port I/O, serial communication and CPU topology detection. Interrupt routing is in [APIC](INTERRUPT_HANDLING.md); PCI/device-specific access is in [drivers](../drivers/README.md). The source is `hal/src/`.

## CPU operations (`cpu.rs`)

| Function | Effect |
|---|---|
| `halt()` | HLT, return after an interrupt when permitted |
| `enable_interrupts()` / `disable_interrupts()` | Set or clear local CPU interrupt enable |
| `enable_sse()` | Enable the x87/SSE state required by task FXSAVE/FXRSTOR on the current CPU |

The boot CPU enables SSE before scheduler use and AP callbacks repeat it. Never enable interrupts before installing the IDT. Use `x86_64::instructions::interrupts::without_interrupts` for scoped protection where the prior interrupt state matters.

## Port I/O (`io.rs`)

| Function | Type |
|---|---|
| `inb(port: u16) -> u8` / `outb(port: u16, value: u8)` | 8-bit |
| `inw(port: u16) -> u16` / `outw(port: u16, value: u16)` | 16-bit |
| `inl(port: u16) -> u32` / `outl(port: u16, value: u32)` | 32-bit |

These functions are unsafe. The caller must know the device, supported transfer width, ordering and allowed port range. MMIO devices instead use mapped addresses from the kernel initialization mapper. HAL does not provide DMA isolation.

## Serial (`serial.rs`)

`init_serial()` sets up COM1. `serial_print`, `serial_print!` and `serial_println!` produce diagnostic output. `serial_read_byte() -> Option<u8>` is nonblocking. The `SerialPort` type exposes `new`, `is_data_ready`, `read_byte`, `write_byte`, and `write_str`. Normal callers use the global interface. Serial locks are acquired with local interrupts disabled so a preempted writer cannot deadlock the same CPU's interrupt/syscall path. `copy_recent_log(dst) -> usize` copies retained log bytes for panic reporting.

```rust
hal::init_serial();
hal::serial_println!("Serix starting");
if let Some(byte) = hal::serial::serial_read_byte() {
    hal::serial_println!("received {}", byte);
}
```

Panic/exception paths may lack a working serial console on physical hardware. The [graphics reference](GRAPHICS_API.md) covers the fallback framebuffer report.

## Topology (`topology.rs`)

`get_core_type_info()` reports `CoreTypeInfo { kind, leaf_supported, raw_type }` based on CPUID leaf 0x1A when available. Kinds are `Performance`, `Efficiency`, and `Unknown`. `get_core_type()` returns just the classification. Unknown is expected on CPUs and hypervisors without the leaf. This is diagnostic information, not a policy that pins tasks to P/E cores. Logical CPU IDs are assigned by boot and looked up through `apic::ipi::current_logical_id`, independent of CPUID core-type reporting.

## Boundaries and tests

HAL functions are kernel internal. Userspace reaches hardware indirectly through authorized syscalls and services. For physical-hardware changes, use the architecture reference workflow and the QEMU boot/recovery tests. The current portable ISO requires no serial cable, but serial is the primary automated testing channel.
