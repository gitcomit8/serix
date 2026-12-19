# Framebuffer and Console API

> Current implementation: Serix v0.1.0 · 2026-12-19 · `dev`

## Design

Serix renders a single text TTY on Limine's linear framebuffer with an 8×16 ASCII bitmap font. There is no GPU acceleration, compositor or graphics userspace API. The kernel accepts only 32-bit-per-pixel framebuffers with valid dimensions, alignment and pitch. Invalid or absent framebuffers disable graphical console initialization while serial remains available. Pixel memory uses four-byte BGRA writes.

`kernel/src/init/graphics.rs` obtains the framebuffer response and calls the graphics crate. `graphics/src/console/mod.rs` owns `Tty`, `KERNEL_TTY`, scrolling and CSI parsing. All normal global console operations disable local interrupts before acquiring the mutex. The stdout inode writes userspace output to both serial and the framebuffer. Kernel `kprint!`/`kprintln!` write only to the framebuffer.

## Public API

| API | Contract |
|---|---|
| `unsafe graphics::init_console(base, width, height, pitch, bpp) -> bool` | Validate and install the framebuffer TTY. `pitch` is bytes, dimensions are pixels. |
| `Tty::new(base, width, height, pitch, bpp) -> Option<Tty>` | Construct only when base and geometry are valid. Callers must ensure the buffer is mapped, writable and sufficiently large. |
| `Tty::clear()` | Erase text surface and reset cursor. |
| `Tty::write_char(c)` / `fmt::Write` | Render text, handle cursor movement and scroll. |
| `Tty::set_fg_color(u32)` | Set foreground color. |
| `graphics::kprint!` / `graphics::kprintln!` | Format text into the global console. |
| `graphics::set_kernel_fg_color(u32)` | Set global foreground color. |
| `graphics::clear_console()` | Clear global console when initialized. |
| `unsafe graphics::write_pixel(ptr, offset, &[u8;4])` | Copy four bytes to a caller-validated pixel byte offset. |
| `graphics::panic_render(message)` | Render critical panic text directly to saved framebuffer geometry, independent of the normal TTY lock. |

```rust
use graphics::{kprint, kprintln};
kprintln!("Serix console ready");
graphics::set_kernel_fg_color(0x0000FF00);
kprint!("rsh> ");
graphics::set_kernel_fg_color(0x00AAAAAA);
```

The caller supplies valid memory and must avoid concurrent unsafe direct writes. The normal console tracks CSI `ESC[2J` (erase) and `ESC[H` (home), including sequences split across writes. It does not implement a complete ANSI terminal. Incoming text is consumed through the TTY renderer; unsupported characters are approximated using the font fallback.

## Userspace and panic output

The kernel's standard output inode routes rsh and utility text to the framebuffer console. Standard input is PS/2; the separate recovery kshell also supports serial input. Standard error goes to serial. `rsh clear` writes escape sequences to stdout, and the serial terminal receives those bytes unchanged. The framebuffer removes prior text and moves the cursor home.

The panic path in `kernel/src/main.rs` writes panic location and message to serial and uses a framebuffer fallback that avoids acquiring the regular TTY mutex. Panic framebuffer geometry is initialized only after validation; the panic renderer uses its independent state and may skip unavailable output. This helps users report faults on machines without accessible serial hardware. Boot diagnostics also show raw timer tick progression and scheduling/PS/2 checkpoints before switching to init.

## Validation

`make run` displays the live framebuffer TTY. `scripts/userland-smoke.py` checks the actual captured QEMU framebuffer after `clear` as well as serial escape bytes and power transitions. The v0.0.9 ISO booted on a physical laptop. The v0.1.0 release passed QEMU BIOS and OVMF UEFI boot. The [boot guide](BOOT_PROCESS.md) describes reporting hardware failures.
