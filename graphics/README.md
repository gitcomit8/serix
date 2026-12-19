# Graphics crate

> Current implementation: Serix v0.1.0 · 2026-12-19 · `dev`

The implementation is a single framebuffer TTY over Limine's 32-bpp surface. Unsupported geometry leaves serial diagnostics available. `console/mod.rs` validates surface geometry, writes bitmap glyphs, scrolls, tracks ANSI clear/home across writes, and stores panic framebuffer geometry. `lib.rs` exports `init_console`, `clear_console`, `set_kernel_fg_color`, `panic_render`, `kprint!`, `kprintln!`, and the unsafe low-level `write_pixel`.

Normal console access disables local interrupts around its global lock. The panic renderer avoids the regular TTY lock and is intended for crashes where console output is already wedged. This is a text-console implementation rather than a general-purpose display server. See [graphics API](../docs/GRAPHICS_API.md) for signatures, examples, and limitations. QEMU captures actual pixels to verify `rsh clear`; BIOS and UEFI boot tests reach the prompt.
