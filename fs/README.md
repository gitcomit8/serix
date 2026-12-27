# Filesystem crate

> Current implementation: Serix v0.1.0 · 2026-12-19 · `dev`

The filesystem library contains block abstraction, registry, FAT32, ext2, ext4 implementations and the policy snapshot. Ring 0 uses FAT32/ext2 and an ext4 IPC proxy; ext4d in Ring 3 builds the shared parser/operation code through `fs/user/Cargo.toml`. The feature split avoids kernel-only dependencies in userspace.

| Component | Implementation |
|---|---|
| `lib.rs` | `BlockDev` (512-byte sectors), registry and probe/mount, indexed `VirtioBlockDev`, `PartitionDev`, device inode |
| `gpt.rs` | GPT parser checks signature, revision, sizes, CRCs, metadata bounds and overlapping partitions. Recovers from valid backup metadata after primary corruption on protective GPT disks; partition numbers retain entry indexes. No repair/write-back. |
| `block_cache.rs` | Block cache wrapper, separate from VFS page cache |
| `fat32/` | FAT/BPB, cluster chains, LFN, read/write, create/delete and directory operations |
| `ext2/` | Superblock, group descriptors, inode/block traversal, directory and allocation helpers. Live bootstrap is ext2 read-only. Sparse holes read as zeros. Extents are rejected by ext2 probe. |
| `ext4/` | Parser, extents, directories, HTree, JBD2 code, format, kernel proxy and IPC layout. Live volumes are deliberately journal-free. |
| `policy.rs` | LES path rule snapshots; permission conversion helpers |

At normal boot the kernel exposes `/dev/live1` and `/dev/live2` from the immutable Limine module. It mounts the marker-bearing ext2 volume, then init starts ext4d and replaces root with a read-only ext4 proxy. The daemon can also service a separate optional ext4 data partition. The live system does not need a VirtIO disk. Hardlinks for `ls`, `cat`, `echo`, and `core` are created on the host and read-side inode equality is validated. Runtime links and last-link reclamation passed on journal-free data. Metadata validation and wider Linux interoperability remain open.

```sh
make iso data
scripts/boot-smoke.sh
python3 scripts/userland-smoke.py
```

Guest tests verify read-only isolation, optional writable ext4 readback, and payload bootstrap recovery on disposable images. See [payload](../payload/README.md), [VFS](../vfs/README.md), and [userland](../docs/USERLAND.md).


Internal JBD2 replay is bounded and runs before read-only data mounts. The formatter
creates journal-free filesystems. See the [recovery limits and fixture commands](../ext4d/README.md#recovery-on-the-optional-data-partition).
