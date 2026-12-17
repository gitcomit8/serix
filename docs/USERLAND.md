# Serix Userland

> **Status** · B4 and B5 verified in QEMU · 2026-12-18 · Live Userspace CLI

This file defines the userland Serix presents on a live boot: the disk layout that carries it, the root layout programs see, the program ABI, who owns boot orchestration, and the exact work remaining before a session is usable.

The goal is **not** installation. The bootloader and live ISO workflow stay as they are; the payload travels on a second disk that the machine reads at boot.

---

## 1. The goal

> **Boot the live ISO, mount a payload disk, and land in `rsh`: a shell running in Ring 3, starting unprivileged programs from a read-only ext4 userland, with init owning the boot sequence instead of the kernel.**

The normal boot starts one user process from disk. Ring 3 init launches both daemons and the interactive shell. The Ring 0 kernel shell is reserved for recovery.

### Definition of done

A recorded session that does all of the following on one boot:

1. The payload disk is attached as a second virtio disk; the kernel finds its bootstrap partition by marker and starts `/sbin/init` from it.
2. `init` starts `ext4d`, mounts the ext4 userland partition read-only at `/`, and mounts the data partition at `/mnt`.
3. `init` starts `policyd`, loads `/etc/serix/policy.toml`, and starts `/usr/bin/rsh`.
4. `rsh` reaches a prompt with no kernel shell involvement; `ls /bin` shows `ls`, `cat`, `echo`, and `core` as names for the same inode.
5. `ls /usr/bin`, `ls /`, `ls /tmp`, and `ls /root` resolve to the partitions and RAM directories defined below.
6. `run hello Ayaan` prints `Hello, Ayaan! argc=2`. The shell consumes `run`. The child receives the executable path and `Ayaan`. Add `again` to exercise `argc=3`.
7. `run missing` prints `not found` and returns to the prompt; `echo $?` reports the decoded exit status.
8. Exiting `rsh` restarts it; killing `ext4d` or `policyd` is visible in the log.
9. Removing the payload disk boots to `kshell` after a retry, with a message explaining why.
10. Fifty sequential program starts do not exhaust memory or leave zombies.

---

## 2. Locked decisions

These came from the design interview and are not open for reinterpretation here.

| Area | Decision |
|---|---|
| Directory primitive | `opendir` handles; **no** kernel cwd. `rsh` tracks its own cwd. |
| Executable roots | `/bin` and `/usr/bin`, searched in that order. |
| Utility packaging | Multiplexed core binary plus standalone ELFs allowed. |
| Multiplexing | Real hardlinks, argv[0] dispatch. |
| Payload delivery | Second disk; GPT; ext2 bootstrap + ext4 userland. |
| Payload access | Mounted read-only; never written at runtime. |
| Payload identification | Marker file on the bootstrap partition. |
| Init | `/sbin/init` from the payload; owns shell, daemons, policy, mounts. |
| Shell | `/usr/bin/rsh` defaults to the in-tree live shell. Set `RSH_BIN` to package an external build. |
| Shell respawn | Always restart after exit or crash. |
| Spawn rights | Shell may start programs only from `/bin` and `/usr/bin`. |
| Descriptor inheritance | All open descriptors; parent and child share the same `OpenFile`. |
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
3. Probe each readable partition for the marker `/SERIX.MRK`. The first match is the payload bootstrap volume.
4. Mount that partition read-only at `/`. Verify `/sbin/init` and `/sbin/ext4d` exist and are ELF.
5. Mount the RAM directories at `/dev`, `/proc`, `/tmp`, `/root` so they survive the later root remount.
6. Spawn `/sbin/init` with `parent_id = 0`, passing the boot partition's disk path as `argv[1]`.
7. If no marker is found, retry for a bounded period (late PCI/USB enumeration), then start `kshell` with a serial explanation.

The kernel does **not** mount ext4, spawn `ext4d`, spawn `policyd`, or synthesize a policy file after this milestone.

### 3.2 Init

1. Spawn `/sbin/ext4d` from the bootstrap volume and wait until its request port answers.
2. Mount partition 2 of the payload disk read-only at `/`. The current mount syscall returns zero on success. Init retains its bootstrap admin capability, and later spawns receive the new root.
3. Spawn `/sbin/policyd` from the ext4 root, read `/etc/serix/policy.toml`, and apply it with `SYS_POLICY_RELOAD`.
4. Locate the data disk: the first GPT disk other than the payload disk with an ext4 partition; mount it at `/mnt`. Failure only logs.
5. Spawn `/usr/bin/rsh` and loop forever: wait for it, log its status, start it again.

### 3.3 Why the bootstrap partition exists

The kernel has no ext4 reader; the ext4 mount path is an IPC stub whose daemon lives on the payload. A small partition that the kernel *can* read breaks that cycle without a second ext4 implementation. Only `/sbin/init` and `/sbin/ext4d` live there.

**Implemented as ext2, not FAT32.** The kernel already has an ext2 reader (`fs/src/ext2/`), which is the only property this partition needs, and building an ext2 image needs only `mke2fs` — already required by `make disk` — while FAT32 would add `mkfs.fat` and `mtools` to the prerequisites. `make payload` builds the image; see [../payload/README.md](../payload/README.md).

---

## 4. Disk layout

### 4.1 Payload disk

| Partition | Type | Filesystem | Size | Contents | Access |
|---|---|---|---|---|---|
| 1 | Linux filesystem | ext2, 1 KiB blocks | 16 MiB | `/SERIX.MRK`, `/sbin/init`, `/sbin/ext4d` | read-only |
| 2 | Linux filesystem | ext4 | remaining | `/bin`, `/usr/bin`, `/sbin`, `/etc`, `/boot` | read-only |

`/SERIX.MRK` is a small text file carrying a layout version, e.g. `serix-payload 1`. It is the only marker the kernel needs, and it lives on the one filesystem the kernel can parse.

Partition 2 is found by convention (same disk, partition 2), which is why the boot partition's disk path is passed to init as `argv[1]`. No partition auto-detection by content is required.

### 4.2 Data disk

| Partition | Type | Filesystem | Contents | Access |
|---|---|---|---|---|
| 1 | Linux filesystem | ext4 | user data, mounted at `/mnt` | read/write |

Any GPT disk that is not the payload disk and has an ext4 partition is eligible. The first one found wins. Missing data disk leaves `/mnt` empty.

### 4.3 Host build

Both disk images are host artifacts: GPT written with a partitioning tool, filesystems created with `mke2fs -d` (ext2 bootstrap, ext4 userland), userland extracted onto the ext4 partition, and the whole thing attached as a second virtio disk in QEMU. The build must be reproducible and its checksum recorded. No kernel-side formatter is required for this milestone.

---

## 5. Root layout

After init finishes, a program sees this tree. Sources differ per path, and only the marked paths are writable.

```
/
├── bin/                  ext4 payload, read-only
│   ├── core              multiplexed implementations
│   ├── ls ─┐
│   ├── cat ├─ hardlinks to core
│   ├── echo┤
│   └── ... ┘
├── usr/
│   └── bin/              ext4 payload, read-only
│       ├── rsh           the shell
│       └── ...           standalone utilities
├── sbin/                 ext4 payload, read-only
│   ├── policyd
│   └── ...
├── etc/                  ext4 payload, read-only
│   ├── motd
│   └── serix/
│       └── policy.toml
├── boot/                 ext4 payload, read-only, reserved and empty
├── dev/                  RAM, writable
│   ├── null
│   ├── console
│   └── sda, sda1, ...    block devices and partitions
├── proc/                 pseudo-filesystem, read-only
│   └── serix/
│       └── cap-audit
├── tmp/                  RAM, writable, cleared on boot
└── root/                 RAM, writable, cleared on boot
```

| Path | Backing | Writable | State |
|---|---|---|---|
| `/bin`, `/usr/bin`, `/sbin`, `/etc`, `/boot` | payload ext4, mounted read-only | no | live |
| `/` (mount point itself) | payload ext4 root | no | live |
| `/dev` | `RamDir` mounted by kernel | yes | exists |
| `/proc/serix/cap-audit` | audit ring pseudo-file | no | exists |
| `/tmp` | `RamDir` mounted by kernel | yes | live |
| `/root` | `RamDir` mounted by kernel | yes | live |
| `/mnt` | data ext4, mounted by init | yes | optional, live |
| `/dev/null`, `/dev/console` | special inodes | n/a | missing |
| `/dev/sda*` | block devices and partitions | device | whole disks plus GPT partitions |

### Layout rules

1. **Search order is fixed:** `/bin` then `/usr/bin`. No `PATH`; the environment is empty.
2. **No extensions.** `ls`, not `ls.elf`.
3. **Static, non-PIE ELF at `0x200000`**, built with `user.ld`. No interpreter, no dynamic linker, no TLS.
4. **No shebang or script execution.**
5. **Hardlinks are real ext4 links.** `/bin/ls` and `/bin/core` share an inode; argv[0] decides behavior.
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
| Arguments | `argc`/`argv`/`envp` copied from the parent at spawn; `envp` is empty (`envp[0] = NULL`) |
| Exit | `SYS_EXIT(0..255)`; parent receives wait-status, code in bits 8–15 |
| Capability slots | 0 stdin, 1 stdout, 2 stderr, 3 root directory; new grants append only |
| Open handles | Returned as one opaque `u64` token, presented on every later call (section 11, decision 1) |
| Descriptor inheritance | All open descriptors; parent and child share the same `OpenFile`, including offset |
| Stdio | fd 0 keyboard, fd 1 framebuffer console, fd 2 serial; inheritable |
| cwd | None in the kernel. `rsh` holds an opendir handle and resolves relative paths itself |
| Runtime | `ulib`-compatible ABI. `rsh` is built in its own repo and must target this ABI |

Capability slot numbering is load-bearing: `ulib` currently hardcodes slots 0–5 and generation 1. Opaque handle tokens (section 11, decision 1) retire the generation constant, so the constants and the return path must change together.

---

## 7. Who owns what

| Concern | Owner after this milestone |
|---|---|
| Disk discovery, GPT, device nodes | kernel |
| Finding the payload, mounting the bootstrap volume at `/` | kernel |
| Starting `/sbin/init`, fallback to `kshell` | kernel |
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
| ext2 read | `fs/src/ext2/` | sufficient for the bootstrap volume (marker scan, `/sbin/init`, `/sbin/ext4d`) |
| FAT32 read/write | `fs/src/fat32/` | not used by the payload; kept for interoperability |
| ext4 read/write through `ext4d` | `fs/src/ext4/` | Separate read-only payload and writable data states. Existing hardlinks resolve to the same inode. |
| Mount table | `vfs/src/lib.rs` | Longest-prefix lookup, replacement on remount, `SYS_MOUNT` and `SYS_UMOUNT` |
| ELF loading | `kernel/src/process.rs` | Disk ELFs, initial argument block and bootstrap grants |
| `SYS_SPAWN` | `kernel/src/syscall.rs` | Path and argv. Programs outside init can start direct children of `/bin` and `/usr/bin`. |
| `SYS_WAIT` | `kernel/src/syscall.rs` | works, wait-status encoding |
| Descriptor handling | `kernel/src/fd.rs` | per-task fds, fresh stdio per spawn, cleanup on exit |
| RamDir/RamFile | `vfs/src/lib.rs` | Temporary root and independent `/dev`, `/proc`, `/tmp`, `/root` mounts |
| Policy | `ulib/examples/init.rs` | Init requests a reload from the payload and checks the daemon response. |
| kshell | `kernel/src/kshell.rs` | Ring 0 fallback only |

---

## 9. Blockers

### B1 — Multi-device block layer

**State.** ✅ Done. `drivers/src/virtio.rs` keeps `BLK_DEVICES: [Once<Mutex<VirtioBlock>>; 8]` and `ISR_CFG_ADDRS`, so each PCI function claims its own slot, IRQ vector (`VIRTIO_BLK_VECTOR + index`), and ISR status address. `store_global()` returns the claimed index, and `fs::VirtioBlockDev::new(index)` carries it into the `BlockDev` layer. `virtio_blk()` is now `virtio_blk_at(0)`.

**Why it blocks.** The payload disk is a second disk by definition.

**Work.**

- [x] Replace the global with a table of devices keyed by a stable id, one per PCI function.
- [x] Make `fs::VirtioBlockDev` carry that id; keep `BlockDev` object-safe.
- [x] Enumerate `/dev/sda`, `/dev/sdb`, ... from the table.
- [x] Add a two-disk QEMU configuration and a test that reads sector 0 of each.

**Done when.** Both disks appear, report distinct capacities, and return distinct data.

**Known limit.** Slots are contiguous, so a failed init in the middle of PCI enumeration hides later devices from `device_count()`. The completion flag is also global to the driver, so concurrent I/O on two disks is not safe; callers currently serialize it.

### B2 — GPT and partition devices

**State.** ✅ Done for the primary GPT. `fs/src/gpt.rs` is a dependency-free parser (host-testable, 11 unit tests) that validates signature, revision, header size, header CRC32, entry-array CRC32, and entry count/size bounds, and rejects a table whole on the first failure. `fs::PartitionDev` presents a partition as a `BlockDev` offset by its start LBA that refuses I/O past its end. Boot publishes `/dev/sdXN` nodes and keeps the whole-disk node.

**Why it blocks.** The payload disk is GPT with two partitions, and the data disk is GPT with one.

**Work.**

- [x] Parse and validate the GPT header: signature, CRC32 of header and entry array, entry count/size bounds.
- [x] Enumerate partitions as `/dev/sdXN`, each a `BlockDev` offset by its start LBA.
- [ ] Reject overlapping, out-of-range, zero-length, and non-`512`-sector-table cases. Out-of-range entries are clipped and zero-length entries skipped, but overlap detection is not implemented and non-512-sector devices are out of scope.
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

**Done when.** Init mounts `/dev/sda2` read-only at `/` and `/dev/sdb1` at `/mnt`, writes to `/` fail with `EROFS`, writes to `/mnt` succeed, and a remount of `/` keeps a previously opened file readable.

### B4 — Payload discovery and bootstrap mount

**Verified in QEMU.** Each of three attempts reads the GPTs of registered VirtIO devices and probes private read-only ext2 mounts. Rejected roots are dropped. A candidate needs the marker and ELF magic on both startup programs. If loading fails, the kernel restores the previous root. Exhaustion logs the reason and starts kshell.

The kernel passes the disk path as `argv[1]` and compatible GPT ext4 partitions on other disks as subsequent arguments. Device order can change. The ext2 bootstrap remains mounted until init switches roots.

### B5 — Init: orchestration, switch root, respawn

**Verified in QEMU.** The kernel enqueues only `/sbin/init` on normal boot. Init starts ext4d with a read-only partition descriptor and an optional writable data descriptor. A ping checks readiness before the first ext4 mount. Init selects the first compatible data partition, launches policyd, reloads the payload policy, checks the rule count and supervises rsh. Missing data leaves an empty `/mnt`. A startup failure exits init into kshell.

Run the following from the repository root.

```sh
make iso data payload
scripts/boot-smoke.sh
RESPAWNS=50 python3 scripts/userland-smoke.py
```

The four-CPU boot produced these serial checkpoints, with unrelated lines omitted.

```text
[boot] /dev/sdb1 /SERIX.MRK
[boot] /sbin/init pid=2
[init] payload /dev/sdb
[init] ext4d ready
[SYS_MOUNT] /dev/sdb2 -> / (read-only)
[init] policy applied (3 rules)
[SYS_MOUNT] /dev/sda1 -> /mnt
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

The matrix also boots with one CPU, swaps disk order, removes disks, changes bootstrap files on private copies and injects invalid-opcode faults into the shell and daemon. A guest probe checks write isolation, data readback and rejection of unprivileged mounts and policy reloads. Fifty additional restarts exercise child reaping. Physical frames and kernel stacks still accumulate (B12).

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

### B7 — Open handles: slot, generation, and opendir

**State.** `SYS_OPEN` returns a bare fd; capability generations increase on every insert while `ulib` hardcodes 1; directories can be opened but their handles cannot be safely reused. No `opendir`, no relative open.

**Why it blocks.** `rsh` must open `/bin`, list it, and start `/bin/ls`; today a handle's generation is unknowable.

**Work.**

- [ ] Return an opaque `u64` handle token from open and opendir (section 11, decision 1); the kernel validates a per-task generation table on every use.
- [ ] `SYS_OPENDIR(parent_handle, name)` returning a directory handle; `SYS_GETDENTS` takes one.
- [ ] `SYS_OPEN(dir_handle, name)` for relative opens; absolute form retained for the bootstrap.
- [ ] Path normalization: `.`, `..`, duplicate slashes, trailing slash.
- [ ] Update `ulib` constants and every caller in the same change as the ABI.
- [ ] Reject using a generation that was closed and reused.

**Done when.** A program opens `/`, opendirs `bin`, lists it, opens `ls` relative to it, and repeats after closing and reopening, with stale generations rejected.

### B8 — Arguments for spawn

**State.** `argv` reaches the child stack: `SYS_SPAWN` copies a `UserArg[]` array into kernel-owned buffers and lays out `argc`, `argv[]`, `envp[]` and the strings. Two gaps remain — `envp` is always empty and `argv[0]` is the resolved path rather than the invoked name — plus the directory-handle form of the call.

**Why it blocks.** `rsh` cannot pass a filename to `cat` or a name to a program, and argv[0] dispatch cannot work.

**Work.**

- [x] Copy user strings into kernel-owned buffers with per-string and total caps; validate every pointer and validate UTF-8 on the kernel copy, never on user memory.
- [x] The copy must be fault-safe: an unmapped user pointer returns `EFAULT` instead of faulting in Ring 0.
- [x] Reject interior NULs (they would truncate the NUL-terminated copy on the stack) and accept empty `""` arguments.
- [x] Build the stack: `argc`, `argv[]`, `envp[]`, strings, 16-byte alignment at entry, and refuse a block that does not fit the 16 KiB stack.
- [x] `envp` empty: one NULL pointer.
- [x] `ulib`: `argc()`/`arg()` and a spawn wrapper taking `&[&str]`.
- [x] Path plus `argv[]` in the spawn ABI.
- [ ] Directory handle plus name, and `envp[]`, in the spawn ABI.
- [ ] `SYS_SPAWN` must set `argv[0]` to the invoked name, not the resolved path, so hardlinks dispatch.

**Done when.** `/bin/ls` and `/bin/core` invoked as `ls` behave as `ls`, and a test program prints correct `argc` and `argv`.

### B9 — Descriptor inheritance

**Not a v0.1.0 blocker** (demoted 2026-11-14). Only the redirect and pipe items need it; the acceptance session's core path does not.

**State.** Every spawn calls `init_stdio(child_id)` and mints fresh console inodes; nothing is inherited.

**Why it was a blocker.** The decision is all descriptors, shared `OpenFile`, so redirects, pipes, and descriptor passing work.

**Work.**

- [ ] Copy the parent's fd table at spawn, incrementing `OpenFile` references.
- [ ] Share offsets: parent and child see the same cursor for the same `OpenFile`.
- [ ] Release the reference on close in either process; free at zero.
- [ ] No close-on-spawn flag; document that a program may see descriptors it did not open.
- [ ] Pipes: both ends inherited, with read/write end semantics preserved.
- [ ] Rework `init_stdio` so it is only used for the first process (init) and when a parent genuinely has no stdio.

**Done when.** `ls /bin > /tmp/list` writes the listing through an inherited descriptor, and a pipe to a child delivers data with a shared offset.

### B10 — Full authorization enforcement

**State.** Syscall arms check rights individually. Spawn restricts executable paths for non-init callers. The central authorization table and general delegation still need integration.

**Why it blocks.** The decision is full enforcement, and init must hand the shell rights scoped to two directories.

**Work.**

- [ ] Call `authorization_for` once before dispatch; make exceptions explicit and exhaustive.
- [ ] Define the right required for each arm, including spawn, wait, mount, and the bootstrap grants.
- [ ] Replace path-keyed grants with a real delegation mechanism, or a documented spawn policy table.
- [ ] Grant init `SPAWN`, `WAIT`, `PLATFORM_ADMIN`, and directory rights for `/sbin`, `/bin`, `/usr/bin`.
- [ ] Grant `rsh` `SPAWN` scoped to `/bin` and `/usr/bin` only; verify it cannot start `/sbin/policyd`.
- [ ] Audit every denial path for errno correctness and serial logging.
- [ ] Remove the blanket root `READ` once delegation exists.

**Done when.** `rsh` starts `/bin/ls`, is refused when starting `/sbin/policyd`, and a table-driven test exercises allow and deny for every gated syscall.

### B11 — `ulib` and the `rsh` contract

**State.** `ulib` has syscall wrappers and a `write` helper but no formatting, no arguments, no allocator, and `rsh` lives in another repository.

**Why it blocks.** `rsh` must be written against a stable ABI, or it will be rewritten twice.

**Work.**

- [ ] Publish the ABI: syscall numbers, handle encoding, spawn signature, argument layout, error encoding.
- [ ] Shared bump allocator and `_start` shim with `main(argc, argv)`.
- [ ] `print!`/`println!`, string helpers, `args()`, `spawn`, `wait`, `opendir`.
- [ ] Panic handler that prints and exits nonzero.
- [ ] A hello-world built only against the published ABI, used as the compatibility test for `rsh`.
- [ ] Decide where `ulib` lives relative to the `rsh` repository and how both consume it.

**Done when.** A program compiled against the published ABI runs unmodified, and `rsh` builds against the same crate version.

### B12 — Lifecycle and reclamation

**State.** Exit closes descriptors and pushes a zombie; `SYS_WAIT` drops the `TaskCB`. Address spaces, page tables, user pages, and kernel stacks are never freed; the frame allocator has no free operation.

**Why it blocks.** Init restarts the shell forever and the shell starts a process per command, so leaks accumulate without bound.

**Work.**

- [ ] A minimal `free_frame` path: teardown cannot reclaim anything without one. A full reclaiming allocator (coalescing, accounting) is not required for v0.1.0.
- [ ] Tear down the PML4 hierarchy, user mappings, and kernel stack at reap or exit; the orphan path must reach it too.
- [ ] Measure frames across fifty starts; publish the number.
- [ ] Handle a crashed shell without leaking its address space before restart.

**Done when.** Fifty starts and one shell crash leave free frames within a documented bound, with no zombie entries.

---

## Next two implementation steps

The default shell currently uses the in-tree compatibility shell. The cloned sibling repository at `../rsh` contains a richer shell, but its current draft proposes embedding it in the kernel and assumes a different integration model. Keep the disk-loaded Ring 3 init and make `rsh` a normal payload ELF. Do not embed it in the kernel. These steps make the cloned shell the default while keeping capability scope and process lifetime as explicit gates.

### Step 1 — B7 usable directory handles and stable file tokens

**Architecture.** Keep one kernel-owned handle table per task. Each public `u64` token encodes or indexes a slot plus a generation. Validate the generation on every operation and increment it when a slot closes. A handle entry stores an `Arc<dyn INode>`, shared `OpenFile` state where applicable, rights, and file-versus-directory kind. `opendir` returns a directory handle. Relative lookup is resolved beneath that handle. Absolute lookup remains available to bootstrap init. Descriptor inheritance (B9) is not part of this step.

**Functions and interfaces to implement.**

1. `kernel/fd.rs::HandleTable::insert(inode, rights, kind) -> Result<u64, Errno>` allocates/reuses a slot and returns a generation-bearing token.
2. `HandleTable::get(token, required_rights, expected_kind) -> Result<Arc<HandleEntry>, Errno>` checks slot bounds, generation, kind and rights before returning a cloned entry.
3. `HandleTable::close(token) -> Result<(), Errno>` removes one entry, revokes its per-task grant, advances generation and makes stale tokens fail.
4. `HandleTable::close_all()` supports task exit and later address-space reap.
5. `HandleTable::inherit_stdio_from(parent)` is deliberately deferred until B9. For this step, retain fresh stdio setup and use explicit root/directory grants.
6. Add `SYS_OPENDIR` and `SYS_READDIR` dispatch handlers. `sys_opendir(parent, path_ptr, path_len)` copies the path with `copy_user_string`, validates `LOOKUP`, resolves one child, verifies `FileType::Directory`, and inserts a directory handle. `sys_readdir(handle, buffer, length)` validates `READ`, serializes bounded dirents and advances a per-handle cursor.
7. Change `SYS_OPEN` to accept a directory handle plus relative name. Preserve the absolute-root path only for init/bootstrap. Add `vfs::lookup_child(parent, name)` or equivalent and reject `.`/`..`, empty names, embedded NUL, and slash in a single-component relative name.
8. Replace `fd::insert_inode` and hardcoded generation 1 at call sites with handle-table insertion results. Update `SYS_READ`, `SYS_WRITE`, `SYS_SEEK`, `SYS_CLOSE`, `SYS_DUP`, `SYS_DUP2`, `SYS_GETDENTS`, `SYS_MMAP` and `SYS_MUNMAP` to resolve tokens through one validator. `dup` must mint a new token while sharing the same `Arc<OpenFile>` and offset.
9. In `ulib`, expose `Handle`, `DirHandle`, `open_at`, `opendir`, `readdir`, `read`, `write`, `seek`, `dup`, `close` and `Errno`. Remove public assumptions that fd number equals capability slot or that generation is 1.
10. In `../rsh`, change `ShellState` cwd from a string-only convention to a `DirHandle` plus display path. Implement `cd`, path normalization, and `ls` using `opendir`/`readdir`; resolve commands through `/bin` then `/usr/bin`. `src/main.rs` should call the shared ulib entry shim and `read_line`; keep tokenizer and pure shell state logic syscall-free for host tests.

**Validation.** Add kernel tests for token reuse, stale generation, wrong kind, missing rights and directory traversal. Add `ulib` tests for path validation. Boot `make run`, start the cloned RSH from `/usr/bin/rsh`, run `pwd`, `cd /bin`, `ls`, `cd /usr/bin`, run `hello Ayaan`, and verify attempts to traverse outside the granted directories fail. Add a QEMU smoke scenario that closes a directory and proves its old token returns `EBADF`.

**Done when.** RSH runs unchanged from the payload build, lists and opens paths relative to its directory handle, and stale or out-of-scope handles are rejected on QEMU.

### Step 2 — B10 scoped delegation and table-driven syscall authorization

**Architecture.** Make one dispatcher gate authoritative. A syscall descriptor declares required rights and object class. Resolve the presented token once, verify generation, revocation, expiry, type and requested rights, then pass the validated object into the syscall implementation. Process launch receives a delegated executable-directory capability and a specific parent `WAIT` capability. Init retains platform administration. RSH receives `SPAWN` only through `/bin` and `/usr/bin` directory grants. Avoid path-string allowlists as the authority boundary.

**Functions and interfaces to implement.**

1. `authorization_for(nr)` returns a complete `SyscallDescriptor { rights, object_type, handler_class }` for every supported syscall, plus explicit unprotected and unknown-number cases.
2. `authorize_syscall_context(task, descriptor, raw_handle) -> Result<AuthorizedObject, Errno>` centralizes token generation, C-space membership, capability type, rights, revocation and expiry checks. It must not trust numeric fd, PID, port or path as authority.
3. Restructure `syscall_dispatcher` into `authorize_dispatch(nr, args)`, then `dispatch_authorized(AuthorizedCall)`. Remove duplicated, inconsistent per-arm authorization once every arm consumes a validated object.
4. Add `SYS_GRANT` in `kernel/src/syscall.rs` and a `ulib::grant` wrapper. It accepts a source capability, a target child PID and rights subset, verifies the caller owns `DELEGATE`, checks rights attenuation and child relationship, then inserts the derived record into the child's C-space and returns its fresh token.
5. `process::spawn_user_process_args` accepts a `SpawnRequest` containing executable-directory token, relative executable path, argv and envp. Validate and copy the entire request before allocation. Resolve the ELF through the authorized directory and pass the parent identity to the resulting task.
6. `fd::grant_inode` and `grant_bootstrap_ipc` take explicit delegated rights and return the minted capability reference. Give init `SPAWN`, `WAIT`, `PLATFORM_ADMIN`, root lookup and service IPC. Give policyd and ext4d only their configuration/device and IPC rights. Give RSH directory-scoped spawn and wait rights only.
7. Update `SYS_WAIT` to require a wait token bound to the calling task's child set. Update `SYS_MOUNT`, `SYS_UMOUNT`, `SYS_POLICY_RELOAD`, `SYS_SEND`, `SYS_RECV`, `SYS_CREATE_PORT` and filesystem mutation calls to consume authorized objects from the shared gate.
8. Return stable `Errno` values from every failure and log denied authority with task, syscall, object class and required rights. Avoid logging user-provided buffers or secrets.
9. In RSH, make `run` use the granted executable directory handles and pass argv without reconstructing privileged absolute paths. Keep the kernel's init-only bootstrap spawn separate and explicit.
10. Add table-driven tests covering every syscall number, required right, wrong object type, revoked token, stale token, child-versus-nonchild wait, root mount by unprivileged shell, `/sbin/policyd` spawn denial and permitted `/bin/hello` launch. Add QEMU adversarial checks for each denial and expected errno.

**Validation.** First run `cargo test -p capability -p vfs -p ulib` where supported, then `cargo build --release`, `make iso data payload`, `scripts/boot-smoke.sh` and `python3 scripts/userland-smoke.py`. Extend the QEMU script to launch real RSH, verify `/bin/hello` works, prove `/sbin/policyd` and mount/policy admin calls fail, and verify authorized init operations still succeed. Run `make run` for interactive terminal and framebuffer checks.

**Done when.** Every syscall is gated by the central table or explicitly declared unprotected. Init can delegate reduced rights to RSH, RSH can run allowed user programs, and kernel tests plus QEMU show denied operations return the documented errno without changing system state.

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
| 1 | `make payload`: ext2 bootstrap (`/SERIX.MRK`, `/sbin/init`, `/sbin/ext4d`) plus ext4 userland | — | Both partitions mount on Linux |
| 2 | B3 `SYS_MOUNT`, `MS_RDONLY`, read-only `ext4d` | 1 | Writes to `/` return `EROFS` |
| 3 | B8 `argv`/`envp` | — | Test program prints `argc`/`argv[1]` |
| 3b | B13 x87/SSE state saved per task | — | ✅ Two-process XMM stress test passes |
| 4 | B4 marker scan and bootstrap mount at `/` | 1, 2, 3 | **A:** init comes from disk |
| 5 | B5 init owns daemons, mounts, policy, respawn | 4 | **B:** one kernel spawn |
| 6 | B7 `opendir` and opaque handles | 0 | Relative open/list works |
| 7 | B11 ABI and `ulib`, then `rsh` | 3, 6 | **C:** Ring 3 prompt |
| 8 | B10 `SYS_GRANT`, then enforcement | 5, 7 | Scoped spawn proven by a denial |
| 9 | B12 address-space teardown | 5 | Bounded frames over fifty starts |
| 10 | B9 inheritance, B6 hardlinks | 6 | Optional for v0.1.0 |

The live shell exercises the current path-based ABI. Relative handles, descriptor inheritance and bounded address-space teardown remain separate milestones.

**Step 2 before step 3** is deliberate: `MS_RDONLY` is what keeps a wrong write from destroying the payload image during discovery testing.

---

## 11. Interface decisions

Settled 2026-11-14. These constrain implementation; do not reopen them mid-step.

1. **Handle encoding — opaque `u64` token.** Not `(slot, generation)`. The kernel keeps a per-task generation table and validates the token on every use, so `ulib` carries no generation constant and a closed-then-reused handle fails in exactly one place.
2. **Spawn shape — path plus vectors today, `SpawnRequest` when the sixth field lands.** `SYS_SPAWN(path_ptr, path_len, argv_ptr, argc)`, where `argv_ptr` points at an array of `UserArg { ptr, len }`; a zero `argv_ptr` means "argv is just the path". `envp` and a parent directory handle do not fit the five argument registers the dispatcher receives, so once they arrive the call becomes `SYS_SPAWN(request_ptr)` with a `SpawnRequest` read through the usual user-pointer validation, as `SYS_MOUNT` does with `MountRequest`. The absolute-path form survives only for the kernel's bootstrap spawn of `/sbin/init`.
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

- No signals. A hung program cannot be interrupted; recovery is `reboot` from `kshell`.
- No users or permission bits. Read-only means mounted read-only; every process can read everything mounted.
- No persistence outside `/mnt`; `/tmp` and `/root` reset on reboot.
- No networking, no clock beyond timer ticks.
- One console; `rsh` and `kshell` must not both read the keyboard.
- The payload is fixed at build time; changing a utility means rebuilding the disk image.
- `kshell` remains in the kernel as a fallback and bypasses capability checks by construction.

## 13. Non-goals

Disk installation, bootloader installation, UEFI disk boot, networking, dynamic linking, `fork`/`execve`, multi-user, package management. The live ISO and Limine remain the delivery mechanism.
