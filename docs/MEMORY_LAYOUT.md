# Serix Kernel Memory Layout

> Current implementation: Serix v0.1.0 · 2026-12-19 · `dev`

## Virtual address layout

The kernel uses Limine's four-level paging and HHDM response. `VirtAddr` and `PhysAddr` distinguish address types. The HHDM offset is runtime data, and must not be assumed constant.

| Region | Address or range | Ownership |
|---|---|---|
| ELF image | Normally starts at `0x0020_0000` (`user.ld`), must end at or below mmap base | Per-process PT_LOAD pages |
| mmap arena | `0x0000_4000_0000_0000` to `0x0000_7FFF_FFFF_B000` (exclusive end) | Per-process VMA mappings |
| User stack | `0x0000_7FFF_FFFF_B000` to `0x0000_7FFF_FFFF_F000` | 16 KiB, per-process |
| HHDM | Offset reported by Limine + physical address | Kernel physical memory access |
| Kernel stack allocation range | `0xFFFF_B000_0000_0000` to `0xFFFF_D000_0000_0000` | Shared high-half mappings, allocated on demand |
| Kernel heap | `0xFFFF_C000_0000_0000` to `0xFFFF_C000_0010_0000` | Fixed 1 MiB linked-list heap |
| SLUB base | `0xFFFF_D000_0000_0000` | Large-object allocations and size-class cache |
| Kernel image | Higher-half linker layout (`kernel/linker.ld`) | Limine-loaded kernel |

The kernel heap address lies inside the broad reserved kernel-stack range. The current bump allocator consumes only a small prefix from its start. Future stack-range expansion must avoid that heap mapping. There is no general stack guard-page implementation today.

## Boot frame pool and mappings

`StaticBootFrameAllocator` (`memory/src/heap.rs`) is populated from usable Limine memory-map entries before heap allocations. It holds at most 65,536 4 KiB frames (256 MiB of physical allocation capacity even if the machine has more RAM). It consumes frames in the static array and `free_frame` returns exclusively owned frames to the available portion. `free_count()` reports remaining entries. Callers must guarantee the returned frame is unmapped and no context can access it. There is no contiguous-run allocator, general frame-reference counting, coalescing or full-RAM allocator yet.

The boot mapper comes from CR3 and the HHDM. `init_heap` maps its fixed-size heap, then the driver initialization transfers the mapper and allocator into `PAGE_ALLOC: Once<Mutex<PageAllocator>>`. `kernel_root()` remembers the permanent root, and `hhdm_offset()` provides physical-to-virtual translation. SLUB caches large allocations in its shared kernel region. MMIO mappings are added through the initialization mapper, with flags selected for device access.

## User address spaces

`create_user_page_table` allocates and zeroes the PML4 and copies the upper-half entries (256–511) of the active table. User maps occupy independent lower-half entries. `create_mapper(frame, offset)` lets process creation populate an inactive table. ELF segment pages are zeroed before copying file data, including BSS; overlapping segments reuse existing pages. Stack pages are zeroed and receive the argument block. User stack has `argc`, `argv[]`, a null sentinel, `envp[]`, a null sentinel, and string storage. Read and write of an inactive table use HHDM access to its physical leaves.

## Stack and task lifecycle

`memory::kstack::alloc_kernel_stack` reuses a mapped stack of the requested size if one is available and otherwise reserves new virtual pages. The first stack initializes shared kernel mapping structures before user PML4s exist. Process stacks use 1 MiB, kshell 64 KiB and AP setup 4 KiB. The implementation rolls back mapped leaves on partial allocation failure. `recycle_kernel_stack` is unsafe and must run only when the task can no longer execute there.

On `SYS_EXIT` the kernel closes descriptors and stores a zombie. The task switches off its stack before a waiting parent or local orphan reaper can reclaim it. `destroy_user_page_table` validates that the root is inactive, traverses only lower-half entries, releases owned 4 KiB leaf frames and intermediate tables, and returns the PML4. Stack mappings remain cached for reuse without requiring remote invalidation. Frame consumption is bounded during repeated launches, including shell faults. Kernel tasks use the saved permanent root rather than inheriting a terminated user root. Failed process construction and cancelled staged launches unwind owned mappings.

## VMAs and page cache

`VmaManager` stores per-task regions. `allocate_vma_region` chooses aligned gaps in the mmap arena. `map_file_page` uses the active user page table, allocating an independent frame and copying file data through HHDM. Faults attempt demand loading through the backing inode. `unmap_region` releases mapped leaves after local invalidation. Intermediate page-table frames are freed with the address space. The capability-gated mmap syscall and ulib wrappers remain experimental, without full shared-map writeback or general CoW/fork semantics. Ordinary file opens do not establish a complete mmap contract.

`vfs::page_cache` provides cache structures and dirty-page helpers. Filesystem I/O does not yet consistently use a unified coherent cache. `fs::block_cache` is separate from the VFS page cache.

## SMP safety and validation

APIC IPI mailboxes support acknowledged TLB invalidation (`apic::ipi::shootdown`). Physical-frame reuse must follow the established exclusive-ownership contract. General shared mappings and migrating tasks require a complete cross-CPU invalidation/ownership protocol before extending the current teardown. Never free the active page table or current stack. Disable local preemption where locks require it and avoid carrying a page allocator lock across blocking I/O.

The [v0.1.0 lifecycle smoke](USERLAND.md#b12--lifecycle-and-reclamation) measured 63,541 free frames after each of 50 one-CPU launches and 63,537 after each of 50 four-CPU launches. The crash and orphan checks also passed. These are measured fixture values, not fixed requirements on other memory maps. The acceptance bound is a maximum drift of four frames.
