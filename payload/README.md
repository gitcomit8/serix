# Live ISO system image

> Current release v0.1.0 · 2026-12-19

`make payload` builds `payload.img` (96 MiB, GPT), the build intermediate that carries
the userland described in [docs/USERLAND.md](../docs/USERLAND.md). It is
packaged as `/boot/payload.img` inside the ISO. Limine loads the 96 MiB into RAM and the kernel exposes the bytes read-only at `/dev/live`. Distribute only `serix.iso`.

## Layout

| Partition | Sectors | Size | Filesystem | Contents |
|---|---|---|---|---|
| 1 | start 2048, 32768 | 16 MiB | ext2, 1 KiB blocks | `/SERIX.MRK`, `/system/services/init`, `/system/services/ext4d` |
| 2 | start 34816, 159744 | 78 MiB | ext4, 1 KiB blocks, no journal | `/system/bin/core`, `/ubin`, `/bin`, `/usr/bin`, `/tmp`, `/etc/serix/policy.toml` |

Partition 1 is the bootstrap volume: it carries only what the kernel needs
before an ext4 daemon exists. Partition 2 is the userland that `init` mounts
read-only.

## Building

```bash
make payload        # rebuild live programs and both payload partitions
make iso            # build the complete portable medium
make run            # boot only the ISO
```

Both partitions are populated with `mke2fs -d`, so the target needs no loop
device, no mount, and no root. It rebuilds on every invocation, so the image
always matches the current `ext4d` and `init` binaries.

## Bootstrap filesystem is ext2, not FAT32

`docs/USERLAND.md` §3 originally specified FAT32 for the bootstrap volume. It is
built as ext2 instead, for two reasons:

- The kernel already has an ext2 reader (`fs/src/ext2/`), so the volume is
  readable before `ext4d` starts, which is the only property the design needs.
- Building and inspecting a FAT32 image needs `mkfs.fat` (dosfstools) and
  `mtools`, neither of which the normal build requires. The ext2 path needs only
  `mke2fs` and `sfdisk`, which `make disk` and `make gptdisk` already use.

Switching back to FAT32 is confined to the `payload` target in the `Makefile`
plus the marker scan in `kernel/src/init/`, which probes partitions by
filesystem detection rather than by type GUID.

## Verifying without booting

```bash
sfdisk -l payload.img
dd if=payload.img of=/tmp/p1.img bs=512 skip=2048 count=32768 status=none
debugfs -R 'ls -l /system/services' /tmp/p1.img
debugfs -R 'cat /SERIX.MRK' /tmp/p1.img
```

## Source files

Checked in under `payload/`:

- `payload/bootstrap/SERIX.MRK` — the marker the kernel scans for; contents
  `serix-payload 1`.
- `payload/userland/etc/serix/policy.toml` — the policy `init` applies with
  `SYS_POLICY_RELOAD`.

## Programs and persistence

The image builder places `init` and `ext4d` on ext2 and `policyd`, `rsh`, `hello` and `core` on ext4. The host creates hardlinks for `ls`, `cat` and `echo` before populating ext4. Make clones or fast-forwards [rsh main](https://github.com/gitcomit8/rsh/tree/main) in `target/build/rsh` at every payload build and compiles it against this checkout’s `ulib`. The build prints the shell revision and uses a separate Cargo target directory, `target/build/rsh-target`. The checkout is updated by fast-forward only, and the build fails if it cannot obtain the current remote `main`. `RSH_BUILD_DIR` selects an independent checkout and build cache, and `RSH_URL` selects an alternate source for local integration testing. The historical workspace shell remains available for explicit compatibility builds. To package a compatible prebuilt ELF, pass `RSH_BIN=/path/to/rsh` to make.

The persistent 64 MiB `data.img` has one journal-free ext4 partition starting at sector 2048. Use `DATA_IMG` to choose another file. To mount it at `/mnt`, add `serix.data=/dev/sda1` (or the selected NVMe partition path) to the Limine command line for that test ISO. Without that option, `/mnt` stays empty and the shell still starts. The legacy `disk.img` and `gpt.img` fixtures are separate.

Run `python3 scripts/userland-smoke.py` after `make iso data` for keyboard, mount, recovery, and repeated process reclamation checks on disposable images.
