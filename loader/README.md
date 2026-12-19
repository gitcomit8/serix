# ELF loader crate

> Current implementation: Serix v0.1.0 · 2026-12-19 · `dev`

`loader/src/elf.rs` defines ELF64 and program headers, and `load_elf` in `src/lib.rs` validates the header and returns `LoadedImage { entry_point, segments }`. Each `LoadableSegment` carries a virtual address, size, permission flags and zero-padded file data. Segment bounds and allocation size are checked and invalid address ranges refused.

The kernel's `process.rs` reads the complete ELF from an authorized VFS inode, rejects mappings outside the image region, maps the PT_LOAD pages, builds the argument stack, allocates the task kernel stack and unwinds partial allocations on error. Binaries use static linking with `user.ld`; normal user entry is `0x200000`. There is no dynamic linker or PT_INTERP loading contract. The [memory layout](../docs/MEMORY_LAYOUT.md) and [spawn ABI](../docs/KERNEL_API.md#spawn-wait-and-file-operations) describe the complete loader lifecycle.
