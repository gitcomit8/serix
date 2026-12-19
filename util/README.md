# Kernel utilities crate

> Current implementation: Serix v0.1.0 · 2026-12-19 · `dev`

`util/src/panic.rs` provides `oops(msg)` for fatal kernel errors and `halt_loop()` for nonreturning CPU halt. `alloc_error_handler` in `lib.rs` supports the bare-metal allocator failure path. The kernel binary owns the detailed panic handler and graphical fallback; userspace programs have their own panic handlers.

Do not use fatal `oops` for recoverable user/API errors. The IDT routes supported Ring 3 faults to termination instead. For failure diagnostics see [boot process](../docs/BOOT_PROCESS.md) and [graphics API](../docs/GRAPHICS_API.md).
