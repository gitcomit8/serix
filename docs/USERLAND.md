# Serix Userland

> **Status** · Released v0.1.0 · 2026-12-19 · Portable ISO boot and bounded process lifecycle

This file defines the userland Serix presents on a live boot: the disk layout that carries it, the root layout programs see, the program ABI, who owns boot orchestration, and the completed live session and remaining optional or longer-term work.

The released v0.1.0 system is a self-contained live ISO. Limine loads its packaged GPT image into RAM before entering the kernel. Disk installation and native hardware storage are subsequent work.

---

## 1. Completed live CLI goal

> **Boot the live ISO, mount its bundled system image, and land in `rsh`: a shell running in Ring 3, starting unprivileged programs from a read-only ext4 userland, with init owning the boot sequence instead of the kernel.**

The normal boot starts one user process from the ISO module. Ring 3 init launches both daemons and the interactive shell. The Ring 0 kernel shell is reserved for recovery.

### Release acceptance criteria

A recorded session that does all of the following on one boot:

1. Limine delivers the ISO module at boot. Under `/dev/live`, the kernel finds its bootstrap partition by marker and starts `/system/services/init` from it.
2. `init` starts `ext4d`, mounts the ext4 userland partition read-only at `/`, and optionally mounts a compatible data partition at `/mnt`.
3. `init` starts `policyd`, loads `/etc/serix/policy.toml`, and starts `/usr/bin/rsh`.
4. `rsh` reaches a prompt with no kernel shell involvement; `ls /bin` shows `ls`, `cat`, `echo`, and `core` as names for the same inode.
5. `ls /usr/bin`, `ls /`, `ls /tmp`, and `ls /root` resolve to the partitions and RAM directories defined below.
6. `run hello Ayaan` prints `Hello, Ayaan! argc=2`. The shell consumes `run`. The child receives `hello` and `Ayaan`. Add `again` to exercise `argc=3`.
7. `run missing` prints `not found` and returns to the prompt; `echo $?` reports the decoded exit status.
8. Init restarts rsh and permits one policyd replacement per boot. Losing ext4d triggers recovery.
9. A diagnostic ISO without its configured module boots to `kshell` after a retry, with a message explaining why.
10. Fifty sequential program starts do not exhaust memory or leave zombies.

---

## 2. Locked decisions

These came from the design interview and are not open for reinterpretation here.

| Area | Decision |
|---|---|
| Directory primitive | `opendir` handles; **no** kernel cwd. `rsh` tracks its own cwd. |
| Executable roots | `/ubin` and `/usr/bin`, searched in that order in development; older live payloads use `/bin` for the first root. |
| Utility packaging | Multiplexed core binary plus standalone ELFs allowed. |
| Multiplexing | Real hardlinks, argv[0] dispatch. |
| Payload delivery | Limine module in the ISO; GPT; ext2 bootstrap + ext4 userland. |
| Payload access | Mounted read-only; never written at runtime. |
| Payload identification | Marker file on the bootstrap partition. |
| Init | `/system/services/init` from the payload; owns shell, daemons, policy, mounts. |
| Shell | `/usr/bin/rsh` comes from the latest external rsh `main`, cloned to `target/build/rsh` and built against this checkout's `ulib`. Set `RSH_BIN` to select a built ELF. |
| Shell respawn | Always restart after exit or crash. |
| Spawn rights | Shell may start programs only from its two delegated executable directories. |
| Descriptor inheritance | v0.1.0 uses fresh stdio; development spawn requests map selected standard streams and explicit additional descriptors with independent capabilities and shared offsets. |
| Exit status | POSIX wait-status encoding, code in bits 8–15. |
| Capability enforcement | Full `authorization_for` table enforced before dispatch. |
| Handle identity | Open returns an opaque `u64` token; the kernel validates generation internally (section 11, decision 1). |
| Scratch | RAM-backed `/tmp`. |
| Home | RAM-backed `/root`. |
| Devices | `/dev/null` and `/dev/console` in addition to disk nodes. |
| `/boot` | Reserved now, empty, for the future installed layout. |
| Data disk | Separate disk, GPT, one ext4 partition, at `/mnt`; absent is not fatal. |

---

## 3. Boot sequence

### 3.1 Kernel

1. Enumerate PCI and take **all** virtio-blk functions, not just the first.
2. Read the GPT on each disk and expose `/dev/sda`, `/dev/sda1`, ...; partition devices are block devices offset by partition start.
3. Publish the Limine module as `/dev/live` and probe its partitions for `/SERIX.MRK`. Attached disks are eligible only for optional data.
4. Mount that partition read-only at `/`. Verify `/system/services/init` and `/system/services/ext4d` exist and are ELF.
5. Mount the RAM directories at `/dev`, `/proc`, `/tmp`, `/root` so they survive the later root remount.
6. Spawn `/system/services/init` with `parent_id = 0`, passing the boot partition's disk path as `argv[1]`.
7. If no marker is found, retry for a bounded period (three attempts), then start `kshell` with a serial explanation.

The kernel does **not** mount ext4, spawn `ext4d`, spawn `policyd`, or synthesize a policy file after this milestone.

### 3.2 Init

1. Spawn `/system/services/ext4d` from the bootstrap volume and wait until its request port answers.
2. Mount partition 2 of the live image (`/dev/live2`) read-only at `/`. The current mount syscall returns zero on success. Init retains its bootstrap admin capability, and later spawns receive the new root.
3. Spawn `/system/services/policyd` from the ext4 root, read `/etc/serix/policy.toml`, and apply it with `SYS_POLICY_RELOAD`.
4. Mount the first candidate data partition the kernel listed (an ext4 partition on an attached disk) at `/mnt`. Failure only logs.
5. Open the two executable directories. Spawn `/usr/bin/rsh`, delegate both search grants, wait for exit, log its status and repeat.

### 3.3 Why the bootstrap partition exists

The kernel has no ext4 reader; the ext4 mount path is an IPC stub whose daemon lives on the payload. A small partition that the kernel *can* read breaks that cycle without a second ext4 implementation. Only `/system/services/init` and `/system/services/ext4d` live there.

**Implemented as ext2, not FAT32.** The kernel already has an ext2 reader (`fs/src/ext2/`), which is the only property this partition needs, and building an ext2 image needs only `mke2fs` — already required by `make disk` — while FAT32 would add `mkfs.fat` and `mtools` to the prerequisites. `make payload` builds the image; see [../payload/README.md](../payload/README.md).

---

## 4. Disk layout

### 4.1 System image inside the ISO

| Partition | Type | Filesystem | Size | Contents | Access |
|---|---|---|---|---|---|
| 1 | Linux filesystem | ext2, 1 KiB blocks | 16 MiB | `/SERIX.MRK`, `/system/services/init`, `/system/services/ext4d` | read-only |
| 2 | Linux filesystem | ext4 | remaining | `/system/bin`, `/ubin`, `/bin`, `/usr/bin`, `/system/services`, `/etc`, `/boot` | read-only |

`/SERIX.MRK` is a small text file carrying a layout version, e.g. `serix-payload 1`. It is the only marker the kernel needs, and it lives on the one filesystem the kernel can parse.

Partition 2 is found by convention (same disk, partition 2), which is why the boot partition's disk path is passed to init as `argv[1]`. No partition auto-detection by content is required.

### 4.2 Data disk

| Partition | Type | Filesystem | Contents | Access |
|---|---|---|---|---|
| 1 | Linux filesystem | ext4 | user data, mounted at `/mnt` | read/write |

Any attached GPT disk with an ext4 partition is eligible. The kernel lists the candidates and init takes the first. Missing data disk leaves `/mnt` empty.

### 4.3 Host build

Both disk images are host artifacts: GPT written with a partitioning tool, filesystems created with `mke2fs -d` (ext2 bootstrap, ext4 userland), userland extracted onto the ext4 partition, and the system image copied into the ISO as a Limine module. The build must be reproducible and its checksum recorded. No kernel-side formatter is required for this milestone.

---

## 5. Root layout

The current live ISO uses the layout below. The proposed installed hierarchy is recorded in [FHS.md](FHS.md). After init finishes, a program sees this tree. Sources differ per path, and only the marked paths are writable.

```
/
├── system/
│   ├── bin/
│   │   └── core          multiplexed implementation (shared inode)
│   └── services/
│       └── policyd       policy service
├── ubin/                 primary executable directory, hardlinks to core
│   ├── ls, cat, echo
│   ├── env, wc, true, false
│   └── hello, core
├── bin/                  transitional live compatibility directory
│   ├── core              hardlink to /system/bin/core
│   ├── ls ─┐
│   ├── cat ├─ hardlinks to core
│   ├── echo┤
│   └── ... ┘
├── usr/
│   └── bin/              ext4 payload, read-only
│       ├── rsh           the shell
│       └── ...           standalone utilities
├── etc/                  ext4 payload, read-only
│   └── serix/
│       └── policy.toml
├── boot/                 ext4 payload, read-only, reserved and empty
├── dev/                  RAM, writable
│   ├── live, live1, live2  read-only ISO module and partitions
│   └── sda, sda1, ...    optional block devices and partitions
├── proc/                 pseudo-filesystem, read-only
│   └── serix/
│       └── cap-audit
├── home/                 optional data ext4, otherwise empty read-only placeholder
├── tmp/                  data ext4 if provisioned, otherwise RAM
├── ramfs/                volatile frame-backed files, RAM quota
├── root/                 RAM, writable, cleared on boot
└── mnt/                  optional ext4 data disk (empty when absent)
```

| Path | Backing | Writable | State |
|---|---|---|---|
| `/system/bin`, `/ubin`, `/bin`, `/usr/bin`, `/system/services`, `/etc`, `/boot` | payload ext4, mounted read-only | no | live |
| `/` (mount point itself) | payload ext4 root | no | live |
| `/dev` | `RamDir` mounted by kernel | yes | exists |
| `/proc/serix/cap-audit` | audit ring pseudo-file | no | exists |
| `/home` | data ext4 if provisioned, otherwise read-only payload | conditional | persistent with data disk |
| `/tmp` | data ext4 if provisioned, otherwise `RamDir` | yes | conditional |
| `/root` | `RamDir` mounted by kernel | yes | live |
| `/ramfs` | frame-backed files, quota of usable RAM / 8 | yes | volatile |
| `/mnt` | data ext4, mounted by init | yes | optional, live |
| `/dev/null`, `/dev/console` | special inodes | n/a | missing |
| `/dev/live*` | read-only ISO module and partitions | no | live |
| `/dev/sda*` | block devices and partitions | device | whole disks plus GPT partitions |

### Layout rules

1. **Search order is fixed:** `/ubin` then `/usr/bin` on the development payload. Init uses `/bin` as the first directory when booting an older payload that lacks `/ubin`. The shell passes PWD and exported variables to children; executable lookup uses the delegated directory capabilities.
2. **No extensions.** `ls`, not `ls.elf`.
3. **Static, non-PIE ELF at `0x200000`**, built with `user.ld`. No interpreter, no dynamic linker, no TLS.
4. **No shebang or script execution.**
5. **Hardlinks are real ext4 links.** `/ubin/ls`, `/system/bin/core` and transitional `/bin/ls` share an inode; argv[0] decides behavior.
6. **Read-only userland.** Programs that need to write use `/tmp`, `/root`, or `/mnt`; writes to `/bin` fail with `EROFS`.
7. **No permission bits.** Read-only is a mount property, not a mode; there are no users yet.
8. **Case-sensitive.**
9. **`/boot` is reserved and empty** so the installed layout later adds files without moving anything.

---

## 6. Program ABI

| Item | Definition |
|---|---|
| Entry | ELF `e_entry` |
| Text base | `0x200000` |
| Stack | 16-byte aligned at entry (System V layout): `argc` at `[rsp]`, `argv[0..argc]` from `[rsp+8]`, a NULL, then `envp[]` and its NULL, strings above |
| Arguments | `argc`/`argv`/`envp` copied at spawn. The shell passes an empty environment. |
| Exit | `SYS_EXIT(0..255)`; parent receives wait-status, code in bits 8–15 |
| Capability slots | 0 stdin, 1 stdout, 2 stderr, 3 root lookup for ordinary programs. Daemon slots are described in B10. |
| Open handles | Returned as one opaque `u64` token, presented on every later call (section 11, decision 1) |
| Descriptor inheritance | Legacy spawn gives fresh stdio. Extended spawn accepts three stream tokens and up to 16 explicit additional descriptor mappings. |
| Stdio | fd 0 keyboard, fd 1 framebuffer console and serial, fd 2 serial |
| cwd | None in the kernel. `rsh` holds an opendir handle and resolves relative paths itself |
| Runtime | `ulib`-compatible ABI. `rsh` is built in this workspace against the same `ulib` |

Generation 1 is reserved for startup grants. Dynamic handles carry their actual generation. Use `Handle::cap()` to pass a validated token back through the split syscall arguments.

---

## 7. Who owns what

| Concern | Owner after this milestone |
|---|---|
| Disk discovery, GPT, device nodes | kernel |
| Finding the payload, mounting the bootstrap volume at `/` | kernel |
| Starting `/system/services/init`, fallback to `kshell` | kernel |
| Mounting ext4 payload and data disks | init, via a mount syscall |
| Starting and restarting `ext4d`, `policyd`, `rsh` | init |
| Loading policy from the payload | init |
| Path lookups, capability checks, VFS | kernel |
| ext4 parsing, including hardlinks | `ext4d`, read-only for payload; read/write for `/mnt` |
| Shell behavior, builtins, cwd | `rsh` |

---

## 8. What exists, and what it is worth

| Capability | Where | Status against this design |
|---|---|---|
| Multiple virtio-blk functions | `drivers/src/virtio.rs` | table of up to 8 devices, one IRQ vector and ISR address each |
| Whole-disk and partition nodes | `kernel/src/init/filesystem.rs` | `/dev/sda`, `/dev/sdb`, ... plus validated GPT entries as `/dev/sdXN` |
| GPT parsing | `fs/src/gpt.rs` | primary header only; CRC-validated; backup table, overlap detection, and MBR fallback absent |
| ext2 read | `fs/src/ext2/` | sufficient for the bootstrap volume (marker scan, `/system/services/init`, `/system/services/ext4d`) |
| FAT32 read/write | `fs/src/fat32/` | not used by the payload; kept for interoperability |
| ext4 read/write through `ext4d` | `fs/src/ext4/` | Separate read-only payload and writable data states. Existing hardlinks resolve to the same inode. |
| Mount table | `vfs/src/lib.rs` | Longest-prefix lookup, replacement on remount, `SYS_MOUNT` and `SYS_UMOUNT` |
| ELF loading | `kernel/src/process.rs` | Disk ELFs, initial argument block and bootstrap grants |
| `SYS_SPAWN` | `kernel/src/syscall.rs` | A directory token, executable leaf, argv and envp. Only init and RSH have startup launch grants. |
| `SYS_WAIT` | `kernel/src/syscall.rs` | works, wait-status encoding |
| Descriptor handling | `kernel/src/fd.rs` | Generation-checked handles, shared duplicate offsets and explicitly mapped stdio in development |
| RamDir/RamFile | `vfs/src/lib.rs` | Temporary root and independent `/dev`, `/proc`, `/tmp`, `/root` mounts |
| Policy | `ulib/examples/init.rs` | Init requests a reload from the payload and checks the daemon response. |
| kshell | `kernel/src/kshell.rs` | Ring 0 fallback only |

---

## 9. Blockers

### B1 — Multi-device block layer

**State.** ✅ Done. `drivers/src/virtio.rs` keeps `BLK_DEVICES: [Once<Mutex<VirtioBlock>>; 8]` and `ISR_CFG_ADDRS`, so each PCI function claims its own slot, IRQ vector (`VIRTIO_BLK_VECTOR + index`), and ISR status address. `store_global()` returns the claimed index, and `fs::VirtioBlockDev::new(index)` carries it into the `BlockDev` layer. `virtio_blk()` is now `virtio_blk_at(0)`.

**Why it blocks.** This supports optional data volumes and multi-device testing. Live boot obtains the system image from Limine.

**Work.**

- [x] Replace the global with a table of devices keyed by a stable id, one per PCI function.
- [x] Make `fs::VirtioBlockDev` carry that id; keep `BlockDev` object-safe.
- [x] Enumerate `/dev/sda`, `/dev/sdb`, ... from the table.
- [x] Add a two-disk QEMU configuration and a test that reads sector 0 of each.

**Done when.** Both disks appear, report distinct capacities, and return distinct data.

**Known limit.** Slots are contiguous, so a failed init in the middle of PCI enumeration hides later devices from `device_count()`. The development path polls each device's own used ring and rejects timed-out/mismatched completions. Concurrent multi-disk validation remains outstanding.

### B2 — GPT and partition devices

**State.** Development update: strict GPT validation and backup recovery. `fs/src/gpt.rs` is a dependency-free parser (host-testable, 13 unit tests) that validates signature, revision, header size, header CRC32, entry-array CRC32, and entry count/size bounds, and rejects a table whole on the first failure. `fs::PartitionDev` presents a partition as a `BlockDev` offset by its start LBA that refuses I/O past its end. Boot publishes `/dev/sdXN` nodes and keeps the whole-disk node.

**Why it blocks.** The live system image is GPT with two partitions, and the data disk is GPT with one.

**Work.**

- [x] Parse and validate the GPT header: signature, CRC32 of header and entry array, entry count/size bounds.
- [x] Enumerate partitions as `/dev/sdXN`, each a `BlockDev` offset by its start LBA.
- [ ] Reject overlapping, out-of-range, zero-length, and non-`512`-sector-table cases. The development parser rejects malformed nonempty entries and overlaps, with entry-array/usable-LBA bounds and original GPT numbering. Non-512-sector devices remain out of scope.
- [ ] Report partition type, start, and length to serial for diagnostics. Start and length are logged; the type GUID is parsed but not printed.
- [x] Keep whole-disk devices addressable so an unpartitioned disk still works.

**Done when.** `/dev/sda1` and `/dev/sda2` exist for a host-created GPT image, read correct offsets, and a deliberately corrupted header is refused.

### B3 — Mount syscall and read-only ext4 mounts

**State.** Init mounts both volumes with `SYS_MOUNT`. Authorization uses its bootstrap admin capability. The proposed mount-handle return ABI remains open.

**Why it blocks.** Init must mount the payload and data partitions; the kernel must not.

**Work.**

- [ ] `SYS_MOUNT(device_cap, target_path, flags)` returning `(slot, generation)` for the mounted root; `MS_RDONLY` supported.
- [ ] Authorize with `PLATFORM_ADMIN` on the block-device inode; append the new capability without renumbering slots.
- [x] Teach `ext4d` to mount read-only and reject writes with `EROFS` instead of corrupting the image.
- [x] Allow replacing the `/` mount while existing handles stay valid.
- [x] `SYS_UMOUNT` or an explicit refusal to unmount the root.
- [ ] Error paths: busy mount point, unknown filesystem, unreadable superblock, missing device capability.

**Done when.** Init mounts `/dev/live2` read-only at `/` and optional `/dev/sda1` at `/mnt`, writes to `/` fail with `EROFS`, writes to `/mnt` succeed, and a remount of `/` keeps a previously opened file readable.

### B4 — Payload discovery and bootstrap mount

**Verified in QEMU.** Each of three attempts validates the module GPT and probes private read-only ext2 mounts on the module. Rejected roots are dropped. A candidate needs the marker and ELF magic on both startup programs. If loading fails, the kernel restores the previous root. Exhaustion logs the reason and starts kshell.

The kernel passes the disk path as `argv[1]` and compatible GPT ext4 partitions on other disks as subsequent arguments. Device order can change. The ext2 bootstrap remains mounted until init switches roots.

### B5 — Init: orchestration, switch root, respawn

**Verified in QEMU.** The kernel enqueues only `/system/services/init` on normal boot. Init starts ext4d with a read-only partition descriptor and an optional writable data descriptor. A ping checks readiness before the first ext4 mount. Init selects the first compatible data partition, launches policyd, reloads the payload policy, checks the rule count and supervises rsh. Missing data leaves an empty `/mnt`. A startup failure exits init into kshell.

Run the following from the repository root.

```sh
make iso data
scripts/boot-smoke.sh
RESPAWNS=50 python3 scripts/userland-smoke.py
```

The four-CPU boot produced these serial checkpoints, with unrelated lines omitted.

```text
[boot] /dev/live1 /SERIX.MRK
[boot] /system/services/init pid=2
[init] payload /dev/live
[init] ext4d ready
[SYS_MOUNT] /dev/live2 -> / (read-only)
[init] policy applied (3 rules)
[init] no data disk, continuing
rsh> run hello Ayaan
Hello, Ayaan! argc=2
rsh> run missing
not found
rsh> echo $?
127
rsh> exit 7
[init] rsh exited 7, restarting
rsh>
```

The matrix also boots with one CPU, boots with and without optional storage, changes bootstrap files on private copies and injects invalid-opcode faults into the shell and daemon. A guest probe checks write isolation, data readback and rejection of unprivileged mounts and policy reloads. The reclamation matrix exercises fifty consecutive launches on one and four CPUs and repeated shell faults (B12). The v0.0.9 ISO also reached `rsh` on a physical laptop.

### B6 — ext4 hardlinks

**Read side verified.** The image builder creates hardlinks for `ls`, `cat` and `echo`. The guest reports matching inode numbers with `ls -i /bin`.

**Remaining work.** Runtime link creation and unlink accounting on writable volumes.

**Why it was a blocker.** `/bin/core` must serve as `ls`, `cat`, `echo`, and the rest through argv[0] without duplicating bytes.

**Work.**

- [ ] `ext4d` read path: return the inode link count, allow multiple directory entries to resolve to the same inode, and keep names distinct.
- [ ] VFS: no change needed for reads, but confirm two paths to one inode both parse as ELF and both spawn.
- [ ] Write path for `/mnt`: `link`/`unlink` with correct link-count decrement and block freeing only at zero.
- [ ] Reject link creation across filesystems and on read-only mounts.
- [x] A tool or host step that creates the links when building the payload image.

**Done when.** `ls -i`-equivalent reporting shows identical inode numbers for `core` and `ls`, both execute, and deleting one name on the writable data filesystem leaves the other readable with the count decremented.

### B7 — File and directory handles

Implemented in `kernel/src/fd.rs`, `capability/src/cspace.rs` and `ulib`. The C-space allocates slots. A task ID and slot identify the open file, whose capability ID and inode pointer must match the authorized record. Open and duplicate return a positive token with the generation in the high word. Close frees the slot. Reuse and `dup2` replacement change its generation. Aliases share the offset through an `Arc<OpenFile>`.

`opendir` (19) checks directory type. `readdir` (24) shares the aligned dirent format and cursor with `getdents` (18). A non-root directory accepts one UTF-8 component up to 112 bytes. Empty names, NUL, slash, dot and dot-dot fail. Root lookup supports normalized paths across mounts and rejects traversal above root. Ordinary programs retain root lookup for file browsing. Executing a file requires a separate grant.

The packaged shell stores a directory handle and a display path. It opens a new directory before closing the old one, rewinds for repeated listings and rejects traversal above root. A disposable Ring 3 probe checks duplicate offsets, replacement, stale handles after reuse and relative lookup.

### B8 — Arguments for spawn

The B10 request carries argv and envp. The kernel copies and checks the UTF-8 strings, rejects interior NULs, and sets argv[0] to the invoked leaf for scoped launches. The combined strings including terminators fit within 8192 bytes. The ulib wrapper allows 16 entries per vector. The kernel accepts up to 64 per vector. See section 6 for the child stack layout.

### B9 — Descriptor inheritance

**Not a v0.1.0 blocker** (demoted 2026-11-14). Only the redirect and pipe items need it; the acceptance session's core path does not.

**Development state.** The 72-byte spawn request maps selected parent standard streams to child slots 0–2. The 88-byte request also accepts up to 16 explicit file mappings to child slots 8–63. Both use independently authorized capabilities sharing inode and cursor ownership. The legacy request still mints fresh console inodes. The explicit mapping contract supersedes the original proposal to copy the complete descriptor table, preserving capability attenuation and deterministic pipe EOF.

- [x] Install selected descriptors before the child is scheduled, with independent authority and shared offsets.
- [x] Release references on close, failed setup and exit; unused pipe endpoints close normally.
- [x] Preserve bootstrap slots and reject duplicate destinations, stale source tokens and invalid rights.
- [x] Pipe data between children and redirect output through inherited standard streams.

Deep ext4 extent-tree truncation remains storage follow-up work.

The descriptor mapping probe is built with `SERIX_TEST_GRANTS=1 make iso` and run with `python3 scripts/userland-smoke.py --inheritance-only`. It checks duplicate and reserved targets, stale tokens, rights attenuation, sharing between child descriptors and parent, parent close before child execution, child close, generation reuse, and inherited non-stdio pipe data and EOF. Rebuild with ordinary `make iso` for the standard userland matrix and hardware ISO. On 2026-12-21 both the dedicated probe and ordinary QEMU matrix passed, with zero free-frame drift over 50 launches at one and four CPUs. The ordinary BIOS and OVMF UEFI boots and all 15 host tests also passed.

### B10 — Syscall authorization and delegation

`capability/src/dispatch.rs` classifies every supported number. Exit, yield, getpid, getppid, clock ticks, sleep ticks and the private thread word bypass the gate. Unknown numbers return -38. Protected calls begin with slot and generation. The gate validates membership, object class, expiry, revocation and rights before dispatch. Serial denial records contain task, number, authorization class, rights and error. Serix currently encodes EBADF as -9, EPERM as -2, ENOENT as -3 and ECHILD as -10.

| Process | Startup authority beyond stdio |
|---|---|
| init | Root lookup, spawn, wait, control and platform administration in slot 3. Service ports in slots 4–7. |
| ext4d | Request and reply ports in slots 3–4. Read-only payload partition in 5 and optional writable partition in 6. |
| policyd | Request and reply ports in slots 3–4. Read access to the pinned policy file in 5. |
| rsh | Root lookup, wait and power control in 3. Lookup and spawn for `/ubin` (or legacy `/bin`) and `/usr/bin` in 4 and 5. |
| Ordinary child | Root lookup in 3. No spawn, wait, delegation or administration. |

Init's admin spawn accepts the three bootstrap service paths. Init opens `/ubin` (falling back to legacy `/bin` if absent) and `/usr/bin` with delegable launch authority. Ordinary lookup of `/ubin` does not yield SPAWN rights. `SYS_GRANT` (36) takes the source token, direct child PID and rights mask. It derives a live subset and returns the child's token. The kernel stages one shell until both grants are installed, so a newly scheduled shell cannot race init. Other launches resolve a single leaf through the authorized directory inode. `SYS_WAIT` (5) takes the wait token, PID, status pointer and options. It checks the caller's child set.

The interactive shell uses `SYS_POWER` (96) with its slot 3 token and an action of 0 for shutdown or 1 for reboot. The POWER right is independent of PLATFORM_ADMIN. Ordinary children receive neither right. Recovery kshell uses the same kernel power functions. Reboot uses the ACPI reset register when it supports byte writes in I/O space. Shutdown currently assumes the QEMU Q35 S5 sleep type at PM1a port 0x604. It does not implement general AML sleep-state discovery or a filesystem shutdown protocol.

`clear` sends ANSI erase-display and cursor-home sequences to stdout. The serial terminal receives them unchanged. The framebuffer TTY tracks escape sequences across writes and resets its cursor. The smoke test captures QEMU pixels and checks that only the new prompt remains, then requires a second daemon startup after reboot and a successful QEMU exit after shutdown.

Port creation requires CONTROL, writes a slot and generation pair to the output buffer, and returns the allocated internal port ID. The port ID by itself is not authorization. File mutation takes a METADATA grant and one child name. Mount, unmount, format and policy reload require PLATFORM_ADMIN. The legacy policy reader uses the granted inode and requires a 4096-byte output buffer.

### B11 — `ulib` and the `rsh` contract

The external shell uses the current Serix `ulib` for entry, arguments, I/O, directory handles, spawn and wait. RSH uses a reclaiming heap for persistent shell state and keeps 64 history lines. The fallback shell uses a resettable bump allocator. The entry shim forwards the initial stack pointer. Programs that need argv or envp call `capture_args`. The `ulib::env(index)` and `getenv(name)` accessors borrow initial environment entries. `rsh` maintains local variables with `set`, marks existing variables for inheritance with `export NAME`, and removes them with `unset NAME`. The exported environment is copied for each external launch and pipeline stage. The shell supplies its current absolute PWD automatically, leaving up to 15 exported variables within ulib's 16-entry request limit. PWD is a path hint used by the shared `ulib::paths` normalizer; a child still uses capability-checked lookup to open files.

The shell also supports a bounded table of 32 background children. `start PROGRAM [ARGS]` launches a scoped external executable with EOF on stdin and inherited output streams. `jobs` reports running and completed children; `wait [PID]` consumes a retained status or waits for the specified child, and without a PID consumes all tracked jobs. The shell uses nonblocking waits while idle to reclaim completed processes without requiring a separate command. A full table requires waiting for existing jobs before launching more.

The live coreutils executable now provides `env`, `wc`, `true` and `false` through additional hardlinks. `wc [FILE]` prints line, word and byte counts using bounded streaming reads; with no file it reads stdin. Relative file arguments work for both foreground execution and pipeline stages. The shell's current directory remains userspace-managed.

### B12 — Lifecycle and reclamation

**State.** Exit closes descriptors and records a zombie. `SYS_WAIT` releases the inactive child's lower-half page tables and owned user frames, then returns the exit status. Orphaned tasks are reaped on the local CPU after they switch away. Failed ELF mapping, argument construction, kernel stack mapping and capability setup roll back their resources.

The boot frame allocator returns released physical frames to its available list. Kernel stacks are recycled as intact shared mappings of the same size, avoiding cross-CPU invalidations. Their reserved memory is bounded by peak concurrent process count. Kernel tasks use the permanent kernel page table. File-backed mappings use the active user page table and unmap releases owned frames.

**Acceptance.** `python3 scripts/userland-smoke.py` runs 50 consecutive `hello` launches with one CPU and four CPUs. Each launch must produce one reap record, and the difference between the highest and lowest free-frame count must be at most four frames. Three consecutive shell faults must also be reaped within the same frame bound. The recovery path checks daemon and init reclamation. The local QEMU validation measured 63,541 free frames after every one-CPU launch and 63,537 after every four-CPU launch (zero drift in both 50-launch runs). The current allocator is still limited to the boot frame pool, and general SMP task migration, shared-frame ownership and returning idle kernel-stack pool pages to the physical allocator are subsequent work.

---

## Reproducing B7 and B10 checks

Run these commands from Serix using the bundled shell sources. The workspace uses `fs/user/Cargo.toml` to compile the shared filesystem sources without kernel-only features. The kernel and the two daemons select their linker scripts in separate build scripts.

```sh
cargo build --release
SERIX_TEST_GRANTS=1 make iso data
scripts/boot-smoke.sh
RESPAWNS=50 python3 scripts/userland-smoke.py
make run
```

The optional build variable enables init checks for notification and ordinary ports, grant amplification, unrelated targets and nonchild wait. The smoke script uses disposable disks. It checks boot recovery, daemon readiness, shell crashes, mount isolation and all protected syscall numbers with stale generations. The packaged shell banner enables additional keyboard checks. Use `make iso RSH_BIN=target/x86_64-unknown-none/release/examples/rsh` to exercise the fallback.

Run host library tests outside the workspace to avoid the bare-metal Cargo configuration.

```sh
root=$PWD
toolchain=$(rustup show active-toolchain | cut -d' ' -f1)
(cd /tmp && cargo +"$toolchain" test --lib --manifest-path "$root/Cargo.toml" \
    --target x86_64-unknown-linux-gnu -p capability -p ulib -p vfs)
rustc --edition 2024 --test ulib/src/paths.rs -o /tmp/rsh-paths
/tmp/rsh-paths
rustc --edition 2024 --test target/build/rsh/src/tokenizer.rs -o /tmp/rsh-tokens
/tmp/rsh-tokens
rustc --edition 2024 --test target/build/rsh/src/parser.rs -o /tmp/rsh-parser
/tmp/rsh-parser
```

The host matrix checks correct and incorrect object classes and rights, stale generations, revocation and expiry. The restart test checks continued operation. The B12 reclamation test additionally checks frame accounting.

External shell build validation (2026-12-23): rsh `327b168` was freshly cloned from GitHub, rebuilt against this checkout and packaged byte-for-byte into the ext4 payload. A cached build refreshed the remote, and a local fixture advanced `main` to verify fast-forward updates. Five host parser/expansion tests, BIOS boot, USB keyboard input on one/four CPUs, OVMF UEFI USB input and explicit descriptor inheritance passed. The full userland matrix passed across the initial run and a resumed run after correcting an assertion for interleaved kernel process diagnostics; both 50-launch reclamation runs had constant free-frame counts.

### B13 — Extended CPU state (x87/SSE)

**State.** ✅ Done. Every `CPUContext` carries a 512-byte, 16-byte-aligned `FxSaveArea` at offset 160 (pinned by compile-time assertions), and `context_switch()` saves and restores it with `fxsave64`/`fxrstor64` on every switch — eagerly, so no lazy-restore bookkeeping and no `#XF` path is needed. `hal::cpu::enable_sse()` clears `CR0.EM`, sets `CR0.MP`, and sets `CR4.OSFXSR`/`CR4.OSXMMEXCPT` on the BSP and on each AP in `init/cpu.rs`. `ulib/examples/fputest.rs` is the stress program: a naked `_start` that forwards the entry RSP so `argc` survives, a parent that spawns two workers, and workers that write distinct x87/MMX/SSE patterns, spin long enough to be preempted, then verify every register.

**Why it blocks.** A timer preemption between two Ring 3 tasks can silently corrupt one task's x87/XMM state. The failure surfaces as wrong data far from its cause, which makes it the most expensive kind of bug to find after `rsh` exists.

**Work.**

- [x] Enable `CR4.OSFXSR` and `CR4.OSXMMEXCPT` on every CPU (plus `OSXSAVE` and `XCR0` if XSAVE is used). — FXSAVE form only; `hal::cpu::enable_sse()` runs on the BSP and on every AP.
- [x] Give each task a save area (FXSAVE: 512 bytes, 16-byte aligned; XSAVE: sized from CPUID leaf 0xD) and save/restore it across context switches, eagerly or lazily. — eager FXSAVE; XSAVE and lazy restore stay deferred (see Phase 10 below).
- [x] Decide and document whether kernel code may use SSE; if it may not, enforce it in the target spec. — kernel code may use SSE: `CR0.EM` is cleared and the same eager save covers Ring 0 tasks such as `kshell`, so no target-spec change is needed. Nothing in the kernel uses SSE today.
- [x] Stress test: two Ring 3 programs each hold a distinct XMM/x87 pattern and verify it across preemptions. — both workers report `mismatches=0`; 5/5 boots at `-smp 4`.

**Done when.** The two-process stress test completes with no mismatch across preemptions on multiple CPUs — verified at `-smp 4` (5/5 boots). A single-CPU run was not repeated after the scheduling fixes, so that half of the original criterion is unverified.

## 10. Order of work

Ordered for independently demonstrable checkpoints. Each step ends in a bootable system, so a slip later does not invalidate the earlier proof.

| Step | Work | Depends on | Checkpoint |
|---|---|---|---|
| 0 | Interface decisions (section 11) | — | Recorded |
| 1 | `make payload`: ext2 bootstrap (`/SERIX.MRK`, `/system/services/init`, `/system/services/ext4d`) plus ext4 userland | — | Both partitions mount on Linux |
| 2 | B3 `SYS_MOUNT`, `MS_RDONLY`, read-only `ext4d` | 1 | Writes to `/` return `EROFS` |
| 3 | B8 `argv`/`envp` | — | Test program prints `argc`/`argv[1]` |
| 3b | B13 x87/SSE state saved per task | — | ✅ Two-process XMM stress test passes |
| 4 | B4 marker scan and bootstrap mount at `/` | 1, 2, 3 | **A:** init comes from the ISO module |
| 5 | B5 init owns daemons, mounts, policy, respawn | 4 | **B:** one kernel spawn |
| 6 | B7 `opendir` and opaque handles | 0 | Relative open/list works |
| 7 | B11 ABI and `ulib`, then `rsh` | 3, 6 | **C:** Ring 3 prompt |
| 8 | B10 `SYS_GRANT`, then enforcement | 5, 7 | Scoped spawn proven by a denial |
| 9 | B12 address-space teardown | 5 | Bounded frames over fifty starts |
| 10 | B9 inheritance, B6 hardlinks | 6 | Optional for v0.1.0 |

The live shell exercises relative handles, scoped spawn, and bounded address-space teardown. Writable-volume hardlink accounting remains follow-up work.

**Step 2 before step 3** is deliberate: `MS_RDONLY` is what keeps a wrong write from destroying the payload image during discovery testing.

---

## 11. Interface decisions

Settled 2026-11-14. These constrain implementation; do not reopen them mid-step.

1. **Handle encoding** uses a 64-bit token with a 32-bit slot and generation. The sign bit is reserved for errors.
2. **Spawn** uses `SYS_SPAWN(slot, generation, request_ptr, 48)`. Six consecutive 64-bit words hold the name pointer and length, argv pointer and count, and envp pointer and count. Each vector entry contains a pointer and byte length.

3. **Delegation — `SYS_GRANT`.** Explicit transfer of rights on a capability, with the receiver's slot chosen by the kernel. A path-keyed spawn table cannot express "this shell may spawn from `/bin` and `/usr/bin`" without duplicating the policy engine.
4. **Daemon readiness.** Init sends a ping and yields between reply checks. The bounded wait lets a failed daemon trigger recovery.
5. **Bootstrap volume and marker — `/SERIX.MRK` containing `serix-payload 1\n`.** The marker's only job is to identify the volume; the version line lets a future boot refuse a payload it cannot read.
6. **Payload partition — partition 2 on the marker's own disk.** Keeps init free of a second scan; section 3.2 already depends on the convention.
7. **`ulib` ownership — this repository, consumed by `rsh` as a path dependency.** The ABI therefore ships with the kernel that implements it.
8. **Data disk selection — first non-payload GPT disk with an ext4 partition.** No second marker; absence is not fatal.
9. **`core` under its own name — prints usage and exits 2.**
10. **`rsh` cwd — a directory handle held by the shell.** The kernel has no cwd, so relative resolution belongs to the shell.

---

## 12. Accepted limitations for v0

- `kill PID [9|15]` requests default termination of a direct runnable or timer-sleeping child. Pipe/IPC wait cancellation and catchable signals are still pending.
- No users or permission bits. Read-only means mounted read-only; every process can read everything mounted.
- Provisioned data disks expose persistent `/home` and disk-backed `/tmp` as aliases of `/mnt/home` and `/mnt/tmp`. Without those directories, `/tmp` remains volatile and `/home` is empty. `/root` resets on reboot.
- No networking. The native clock reports uncalibrated BSP ticks; `ticks`
  prints the count, and `sleep TICKS` waits on the scheduler timer queue.
- One console; `rsh` and `kshell` must not both read the keyboard.
- The payload is fixed at build time; changing a utility means rebuilding the ISO.
- `kshell` remains in the kernel as a fallback and bypasses capability checks by construction.

## 13. Non-goals

Disk installation, bootloader installation, installed-system UEFI boot, networking, dynamic linking, TLS, multi-user, package management. The live ISO and Limine remain the delivery mechanism.

Native `exec PROGRAM [ARGS]` in rsh uses the delegated executable directories
and exported environment. It replaces the shell image in place. Init waits
for the same PID and restarts rsh when the replacement exits.

`fork PROGRAM [ARGS]` copies the shell image into a private child which then
execs the named program. The shell retains its own image and waits for the
child. The selected stdio, root lookup and executable directory grants are
explicitly delegated.

`threadcheck` starts native shared-address-space tasks with distinct user
stacks and explicitly selected descriptor capabilities. It checks that
shared memory survives clone and join, that overlapping stacks and exec
while shared are refused, and that a thread can outlive its parent task.
The user address space is freed after its last owner exits.

## Application portability on dev

The default ISO retains the external shell. The [workspace shell](../rsh/README.md)
also supports foreground pipeline interruption and stop/continue. See the
[application plan](APPLICATIONS.md) for separate builds and private QEMU tests.

`ulib::posix` provides Rust wrappers for openat, read, write, close, descriptor
flags, explicit-grant fork and waitpid. Handles preserve generation checks.
Errors use positive errno values, translating native missing-file and permission
errors. Other codes retain their native magnitude, including ambiguous code 12.
This subset has no C ABI, process-wide descriptor integers or implicit inheritance.

Use `edit /tmp/demo.rs` for small source files. Type `a TEXT` to append a line,
`d 1` to remove the first line, `p` to print numbered lines, `w` to write and
`q` to quit. Use `q!` to discard edits. Input commands accept ASCII up to 512
bytes. The file must be UTF-8 without NUL bytes and at most 8 KiB. Save uses
truncate and write, so a failed save can leave partial contents. Keep a backup
of important files. Use a writable persistent volume for changes across reboots.

## Optional M5 account image

The ordinary live image starts rsh. For a login image, set `SERIX_ACCOUNTS` to the
absolute path of a binary enrollment file when running `make iso`. Attach a separate
writable Serix data disk. Each record is a 16-byte NUL-padded lowercase ASCII name
(1–16 letters) followed by the 32-byte SHA-256 digest of the concatenation of
`serix-login-v1`, the padded name and the 32 ASCII hexadecimal digits of a random
128-bit login key. Use independent keys from `secrets.token_hex(16)`. The digest is
public on the image, so human-chosen passwords are unsuitable. See
`scripts/accounts-smoke.py` for disposable enrollment and login examples.

Init authenticates locally and starts a restricted session rooted at
`/mnt/users/<name>`. Slot 8 is the home directory, 9 grants networking, 10 supplies
the derived vault key through a pipe and 11 optionally supplies a DER CA.
Use `whoami`, `put note text`, `cat note`, `store`, `verify` and `logout`.
The vault uses AES-256-GCM. Home files remain plaintext. Isolation depends on
booting the trusted account image and controlling physical access to the disk.

For the local HTTPS fixture also set `SERIX_ACCOUNT_CA` to the absolute DER path
and `SERIX_TIME_PEER=10.0.2.2:24531` at build time. The command
`clone 10.0.2.2:24532 serix.test repo work` connects to that IP and port, checks
the certificate against serix.test and clones into work. See [M5](M5.md) for limits.
