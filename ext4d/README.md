# Ring 3 ext4 service

> Current implementation: Serix v0.1.0 · 2026-12-19 · `dev`

`ext4d` runs as a statically linked userspace service and handles filesystem requests from the kernel ext4 proxy over queued IPC. `make ext4d` builds the binary; the ext2 bootstrap partition carries it so init can start the service before mounting ext4.

Init supplies the payload partition and at most one optional compatible data partition. Bootstrap grants pin the service request/reply ports and block-device inodes (service slots 3–6). Payload is read-only; journal-free data is writable. Journaled data mounts read-only after validation and any required recovery. Readiness is reported to init before the root replacement. The daemon shares filesystem parsing and operations with `fs/user`. The IPC protocol is in `fs/src/ext4/ipc.rs`; kernel delegation and device selection are in `kernel/src/process.rs`.

## Recovery on the optional data partition

The live images disable the journal. On an explicitly selected data partition,
ext4d validates inode 8 and the internal JBD2 log before reporting readiness.
Recovery requires writable storage. It writes committed home blocks, resets the
log, then clears the ext4 recovery flag. A failed recovery leaves the data
partition unavailable. The daemon rejects mutations on journaled mounts because
Serix has no JBD2 writer.

The tested Linux subset uses 1, 2 or 4 KiB blocks and 32-bit ext4 addressing
with metadata checksums disabled. Create fixtures using
`mkfs.ext4 -O ^64bit,^metadata_csum` on a disposable image. The reader handles
JBD2 revoke records, 32/64-bit tags, unchecksummed records and checksum v2/v3.
The journal must use at most four initialized inline extents. The daemon caps
volumes at 64 groups and recovery at 512 combined tags and revokes.
External journals, fast commits, async commits, pending orphan processing,
primary superblock targets and unsupported features refuse the mount.
Legacy unchecksummed journals have no payload integrity check.

Run `python3 scripts/journal-smoke.py --guest` after `make iso data`. The test
needs e2fsprogs, Cargo and QEMU. It creates private image copies and checks the
unmounted results with Linux tools.

General ext4 crash recovery, full writable hardlink accounting and wider Linux ext4 feature compatibility remain unfinished. A startup failure makes init enter recovery; an ext4d exit after readiness also leads to init failure/recovery. See [filesystem](../fs/README.md), [payload](../payload/README.md) and [userland B5](../docs/USERLAND.md#b5--init-orchestration-switch-root-respawn).

### Transactional data partitions

Fresh `make data` images contain a 62,464 KiB ext4 filesystem and a private
redo log in the remainder of the partition. The partition boot sector carries
the format marker `SERIXTX1`. The daemon stages the distinct 512-byte sectors
changed by one mutation request, writes the redo payload, then writes one
commit sector. It checkpoints committed sectors to ext4 and clears the commit
sector before acknowledging success. Recovery validates the record and its
payload before replay. The header and individual log slots occupy separate
4 KiB units. This protocol relies on ordered durable sector writes from the
block device. A committed record can be applied repeatedly.

One transaction holds up to 56 distinct sectors. The driver or daemon can
quarantine a volume after I/O failure. Large application writes may span
several IPC transactions. Applications can call `serix_fsync` on a writable
file descriptor. Rename takes a directory with METADATA authority and two
leaf names. It supports same-directory moves to an unused name.

Older unmarked journal-free images retain their legacy write path. To use
transactional writes, provision a fresh data image and copy files into it.
For offline maintenance use `python3 scripts/ext4-offline.py ACTION SRC DST`
on unmounted **partition** images. Actions are `backup`, `restore` and
`repair`. The destination must be new. Preserve the partition tail when
copying the image. Replay a pending transaction by booting a private copy
before running Linux repair on it.
