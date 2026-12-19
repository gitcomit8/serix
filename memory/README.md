# Memory management crate

> Current implementation: Serix v0.1.0 · 2026-12-19 · `dev`

The crate owns page tables, physical frame allocation, the kernel heap, SLUB, kernel stack mappings and per-task VMAs. The [memory layout](../docs/MEMORY_LAYOUT.md) is the canonical address reference.

| File | APIs and purpose |
|---|---|
| `lib.rs` | `PAGE_ALLOC`, runtime `hhdm_offset`, `kernel_root`, `init_offset_page_table`, `create_user_page_table`, `create_mapper`, `destroy_user_page_table` |
| `heap.rs` | `StaticBootFrameAllocator::new`, `allocate_frame`, unsafe `free_frame`, `free_count`, `init_heap` and `HEAP_ALLOCATOR` |
| `kstack.rs` | `init_kstack_region`, `alloc_kernel_stack`, unsafe `recycle_kernel_stack` |
| `slub.rs` | `init`, `alloc_kernel_object`, `free_kernel_object`, size-class reuse |
| `vma.rs` | `Vma`, `VmaManager`, `allocate_vma_region`, `map_file_page`, `handle_page_fault`, `unmap_region` |

The fixed physical pool is capped at 65,536 frames, and the heap uses 1 MiB at `0xFFFF_C000_0000_0000`. The HHDM is read from Limine. User roots copy kernel upper-half mappings; only owned lower-half mappings are destroyed on reap. Stacks are recycled with their existing shared kernel mappings. Never free an active stack/root or a frame that still has a mapping owner. `PAGE_ALLOC` protects global allocations, and callers must not hold it across blocking VFS I/O.

The v0.1.0 tests show zero free-frame drift across 50 starts on each of one and four CPUs. Mmap uses the active user root; shared writeback, full frame-reference accounting, generalized SMP migration and returning idle stack pool pages are future work. See [lifecycle evidence](../docs/USERLAND.md#b12--lifecycle-and-reclamation).
