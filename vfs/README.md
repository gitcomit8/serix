# Virtual filesystem crate

> Current implementation: Serix v0.1.0 · 2026-12-19 · `dev`

The VFS abstracts files, directories and devices through `INode: Send + Sync`, held in `Arc<dyn INode>`. `FileType` records node kind. `RamDir` and `RamFile` provide in-memory implementations. `ReadOnlyINode` enforces read-only operations across the wrapped tree. The kernel's descriptor table is external to this crate in `kernel/src/fd.rs`.

| API | Role |
|---|---|
| `mount(path, root)` / `mount_with_flags(path, root, read_only)` | Install or replace the mount on a normalized path |
| `is_read_only(path)` | Determine mount read-only state |
| `umount(path)` | Remove a mount (root is protected) |
| `set_root(root)` | Establish the VFS root |
| `lookup_path(path)` | Resolve with longest-prefix mount matching and component lookups |
| `canonicalize`, `canonicalize_with_symlinks` | Normalization helpers; complete symlink semantics remain future work |
| `page_cache::{Page, PageCache, init_page_cache, get_page_cache}` | LRU/cache helpers and dirty writeback hooks |

Init switches from ext2 bootstrap to read-only ext4 root; independent `/dev`, `/proc`, `/tmp`, `/root` mounts survive. Optional `/mnt` is an independent data mount. File and directory handle identity is enforced by the kernel's C-space/dispatch layer, and open files have shared offsets within a task. Raw VFS lookup is kernel-internal. Existing references survive root replacement through their `Arc`s. The cache is initialized with a 256-page limit, but coherent writeback across all filesystem drivers remains pending. See [userland layout](../docs/USERLAND.md), [filesystem crate](../fs/README.md) and [kernel API](../docs/KERNEL_API.md).
