# Serix native userspace library

> Current implementation: Serix v0.1.0 · 2026-12-19 · `dev`

`ulib` is a no-std library for statically linked Serix programs. `entry!` supplies the entry shim; `capture_args`/`argc`/`arg` read the initial stack. `fmt` and `io` expose console formatting and I/O. `heap::BumpAllocator` supports small disposable programs. `CapabilityRef`, `Handle` and `DirHandle` carry the slot/generation ABI; prefer `open_at`, `opendir`, `readdir` and handle methods. `spawn_at` invokes a leaf under an authorized executable directory; `serix_wait` returns child PID and encoded status. Other wrappers are in `src/lib.rs`. Some legacy wrappers (including mmap and pipe) are experimental; see the [native API](../docs/KERNEL_API.md) for current kernel argument shapes.

```rust
#![no_std]
#![no_main]
use ulib::*;
entry!(main);
#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! { exit(1) }
extern "C" fn main(rsp: usize) -> ! {
    unsafe { capture_args(rsp) };
    println!("hello argc={}", argc());
    exit(0)
}
```

`make init` builds the init, fallback rsh, coreutils and volume-test examples. `make payload` packages the live artifacts, and `make iso` creates the complete boot medium. See [`user.ld`](../user.ld) and [userland ABI](../docs/USERLAND.md). External programs must be built against the corresponding kernel ABI. Init assigns service-specific rights; ordinary programs receive root lookup and standard streams. Standard descriptors are fresh on each spawn. General descriptor inheritance and POSIX compatibility are future work.
