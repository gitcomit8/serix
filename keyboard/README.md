# PS/2 keyboard crate

> Current implementation: Serix v0.1.0 · 2026-12-19 · `dev`

The kernel's keyboard IRQ handler reads the controller data byte and calls `keyboard::handle_scancode`. The crate maintains a fixed-size input ring and translates supported set-1 scancodes including shift-modified letters and punctuation. `pop_key() -> Option<u8>` returns queued bytes and `enable_keyboard_interrupt()` handles controller interrupt configuration. PS/2 controller self-test and scanning initialization are implemented in `kernel/src/init/cpu.rs` with serial/framebuffer diagnostics. IRQ vector 33 is acknowledged by the kernel handler.

`kernel/src/stdio.rs` and recovery kshell consume input. QEMU exercises the shell using monitor `sendkey`. The [xHCI driver](../drivers/README.md) also routes USB boot keyboard events into the input queue. QEMU tests cover root-port reconnect. Wider HID support, layouts, hubs and a general input service remain open. See [interrupt reference](../docs/INTERRUPT_HANDLING.md) and [userland checks](../docs/USERLAND.md).
