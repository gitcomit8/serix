# SDD ledger — plan: roadmap-completion (phases 1-2)

## Context
Branch: feat/roadmap-completion
Base: 5900fa6 (dev)
Previous agent left uncommitted changes in fs/src/ext4/* representing Phase 1 (hardlink) and Phase 2 (ext4 reliability) work.

## Uncommitted Changes Analysis
- fs/src/ext4/ipc.rs: Added MSG_LINK constant (Phase 1)
- fs/src/ext4/extent.rs: Enhanced extent validation, free_all support, depth checks (Phase 2)
- fs/src/ext4/inode.rs: Added inode bounds checking, mode validation (Phase 2)
- fs/src/ext4/superblock.rs: Expanded feature policy checks, mount validation (Phase 2)
- fs/src/ext4/bgdt.rs: Added read_checked with comprehensive validation (Phase 2)

## Task Status

### Completed
- Task 1: Baseline tests passed (boot-smoke, userland-smoke)
- Task 2: Fixed compilation error in extent.rs free_all function
- Task 3: Created 6 atomic commits:
  - 9fbfa7d: ext4 metadata validation hardening (superblock, bgdt, inode)
  - 1d9b9fa: extent tree validation and free_all support
  - fde53b8: MSG_LINK IPC message type addition
  - 714c6ee: MSG_LINK handler implementation in ext4d
  - 7b3735c: VFS link trait method and ext4 stub implementation
  - 2fd3764: SYS_LINK syscall stub with metadata authorization

## Current Phase
Phase 1 (Runtime hardlink creation) - FOUNDATION COMPLETE, NEEDS DUAL CAPABILITY
- ✓ MSG_LINK constant added
- ✓ MSG_LINK handler implemented in ext4d
- ✓ VFS link trait method added
- ✓ Ext4 stub link implementation added
- ✓ SYS_LINK syscall number (26) added with authorization
- ✗ Dual capability resolution not implemented (syscall returns ENOSYS)
- ✗ ulib wrapper not added
- ✗ Testing in QEMU with disposable data partition not done

Phase 2 (Ext4 reliability) - PARTIALLY COMPLETE  
- ✓ Metadata validation hardening
- ✓ Extent tree improvements
- ✗ HTree behavior
- ✗ Journal replay
- ✗ Linux interoperability testing

## Next Steps
Phase 1 is blocked on dual capability support. The current syscall dispatcher only resolves one capability per call. To complete hardlink creation:

Option A: Implement dual capability resolution in the syscall dispatcher (significant refactor)
Option B: Design a different interface that works within single-capability constraint
Option C: Defer full link implementation and move to Phase 2/3

Recommended: Move to Phase 2 remaining items (HTree, journal replay) and Phase 3 (NVMe fault injection) while the link foundation is in place. The MSG_LINK handler and VFS trait are ready for when dual capability support is added.

## Phase 1 completion (Ayaan chose Option A, 2026-12-25)
Task: Ruling: SYS_LINK ABI fits 5 args (no arg6 in kernel entry; SYS_FORMAT's arg6 comment is stale) — arg1/2 source file cap, arg3/4 target dir cap, arg5 NUL-terminated name pointer scanned to 112-byte cap — cost if wrong: names >112 bytes rejected, acceptable (valid_leaf caps at 112 anyway).
Task: Ruling: source identified by its own file capability (committed ext4d MSG_LINK + VFS trait semantics), not the plan's parent-dir+name — plan's IPC text predates the committed handler; reworking it would touch 3 committed layers. Cost if wrong: none functionally; LOOKUP-on-source-parent is implicit in holding the file cap.
Task: Ruling: no userland capability ever carried METADATA (open grants READ/WRITE/SEEK/LOOKUP/CREATE_OUTPUT only), so mkdir/unlink/link were unusable from Ring 3 — grant METADATA on objects opened on writable volumes (dir branch + file branch of SYS_OPEN, SYS_OPEN_OUTPUT) — read-only ISO untouched, ext4 stub still rejects non-DATA_VOLUME. Cost if wrong: userland gains mkdir/unlink/link on /mnt only; that partition is the designed writable persistence area.
Task: Ruling: LES policy rules for link deferred — les_bridge::evaluate has zero callers in the kernel (policy engine inert for FS ops); wiring it is a separate phase. Cost if wrong: link authorized by rights only, no path policy, until LES is wired.
Test-first: volumetest hardlink section + userland-smoke "hardlink verified" assertion added before kernel implementation; RED run confirmed fail (nr=26 deny, "volume test failed").
GREEN run 1: still failed — no nr=26 deny (caps resolved) but link op returned EINVAL. Root cause: MSG_LINK wire-format mismatch. mk_req(id, ino, data) writes ino at req.data[0..4] then data at data[4..]. Stub passed d=[src_ino][tgt_dir][nlen][name], so wire became [src_ino][src_ino][tgt_dir][nlen][name]; handler read tgt_dir from data[4..8] = duplicate src_ino, tried to use the source file as target dir, is_dir() failed. Fix: stub d now carries only [tgt_dir][nlen][name] (mk_req adds src_ino), wire = [src_ino][tgt_dir][nlen][name] matching the handler. Working handlers (MSG_CREATE/LOOKUP) follow this same convention: ino at data[0..4], payload from data[4..].
Second bug found by review: serix_link passed name.as_ptr() but a Rust &str is NOT NUL-terminated, so the kernel's NUL scan would read adjacent .rodata. Fix: wrapper copies the name (cap 112) into a 113-byte stack buffer that is explicitly zero-terminated, and passes buf.as_ptr(). Other wrappers (serix_mkdir/unlink) pass ptr+len so they are unaffected.
GREEN run 2 (real root cause of EINVAL): the ext4 stub's `link()` method was defined in `impl INode for Ext4DirStub`, not `Ext4FileStub`. The kernel calls `source.link(...)` where source is the *file* (Ext4FileStub), which had no override, so it fell through to the VFS default `Err("link unsupported")` -> EINVAL (-22). No MSG_LINK IPC was ever sent. Fix: moved `link()` from Ext4DirStub to Ext4FileStub (it uses self.ino as src and target_dir.ino() as tgt — a file-side operation). After the move, QEMU data-partition probe: open_output ok, write=6, serix_link rc=0, open linkdst ok, read via link = "linked" (bytes 108,105,110,107,101,100), unlink rc=0, "hardlink verified", SYS_EXIT status=0.
Test-harness lesson (NOT a code bug): volumetest must be built with the Makefile `init` flags — `RUSTFLAGS="-C relocation-model=static -C link-arg=-Tuser.ld -C link-arg=-no-pie"` (non-PIE, ET_EXEC, entry 0x200000). A plain `cargo build --example volumetest` produces a PIE (DYN) whose first LOAD segment is at vaddr 0x0; the kernel loader does not apply dynamic relocations and does not map page 0, so the probe jumped to IP=0x0 and died before "syscall gate verified". This caused the confusing early-fault failures (green3, debug runs 1-2). scripts/debug-link.py also needs the `/tmp/copy` pipeline preamble (volumetest reads /tmp/copy at line 78) which userland-smoke creates before `run probe`.

PHASE 1 COMPLETE (2026-12-25). Final validation on the rebuilt ISO (make iso, 12:44) with the non-PIE probe:
- `python3 scripts/userland-smoke.py` -> EXIT 0, 14 PASS including "PASS mount isolation and data write" (the hardlink section: create, link, read-through-link, unlink, source survives).
- `bash scripts/boot-smoke.sh serix.iso ... 30` -> EXIT 0 (reached rsh prompt).
Docs updated: KERNEL_API.md LINK row (26), USERLAND.md B6 marked verified + write-path/rejection checkboxes ticked + summary line. Ready for atomic per-layer commits.

Phase 2 next steps:
1. Implement or validate HTree behavior for indexed directories
2. Add JBD2 journal replay support for crash recovery
3. Test with Linux-created ext4 images
4. Run e2fsck validation on various fixtures

Phase 3 can proceed independently with NVMe timeout fault injection testing.

## Phase 2 kickoff (2026-12-26, session 2)

NVMe status confirmed complete: drivers/src/nvme.rs (568 lines, polled PCI driver:
BAR mapping, admin/IO queues, namespace identify, 512/4096 LBA formats), commit
17d68c7 "drivers: add polled xHCI keyboard and NVMe controller support", integrated
at kernel/src/init/drivers.rs:79 and kernel/src/init/filesystem.rs:110-148 (block
layer + GPT exposure). Roadmap records QEMU read/write/readback verified. Phase 3
reduces to fault-injected timeout testing + physical-device qualification only.
Ayaan: start Phase 2. Instruction: atomic commits, NO co-author tags.

HTree investigation (no repo code changed yet):
- fs/src/ext4/htree.rs (561 lines) is a from-scratch approximation, not verified
  against Linux on-disk format:
  - hash_name() uses `ch << (hash % 8)` — not a real ext4 algorithm; magic constants
    0x752f65ab/0x1e0595c9/0xc70f6907 unverified against Linux source.
  - parse_dx_root reads hash_version@8/info_len@9/entries@10; parse_dx_node reads
    hash_version@4/info_len@5/entries@6; traverse_index_block re-reads info_len as
    u16@[5,6] — internally inconsistent, offsets unverified.
  - create_htree_index writes dx_entry {hash@0, block@4} with hash=0 placeholder,
    but parse_dx_root reads the leaf from {block@header_size+0} — writer/parser
    mismatch (leaf always resolves to 0).
  - ext4d mkdir (ext4d/src/main.rs:499-508) calls create_htree_index for EVERY new
    directory, so all Serix-created dirs carry a broken "index" header; lookups
    survive only via the linear fallback in dir::lookup_in_dir (dir.rs:71-97).
    readdir (dir.rs:100-137) linearly scans all blocks — works by accident for
    small dirs, misparses the dx_root block. e2fsck on Serix-written images would
    likely flag these headers.
- Ground-truth experiment (host, /tmp/htree-gt/, scripts analyze.py/analyze2.py/
  find_dx.py; /tmp may not persist — recreate if gone): mkfs.ext4 -F -b 1024
  -O dir_index on 64MiB image; sudo loop mount; 60 files (~46-char names) in
  /indexed; e2fsck -fy clean.
  - Inode 13 flags 0x81000 = INDEX_FL(0x1000)|EXTENTS_FL(0x80000) (values confirmed
    in /usr/include/ext2fs/ext2_fs.h). Extents (0-4):4417-4421.
  - debugfs `ls -l /indexed` lists all 62 entries in HASH order (name_8, name_9,
    name_14, ...) — libext2fs traverses a real dx structure, so indexed data exists.
  - BUT a whole-image scanner assuming dx_root{reserved_zero@0=0, info_length@4}
    finds ZERO dx blocks; block 4417 parses as linear "."(ino13,rec12)/".."(ino2,
    rec1012) entries with extra u32 data at @24 (`00000000 01080000 7b000400
    01000000 467b5d33 03000000 66d5fa79 02000000 12ef7dbc 04000000`).
  - OPEN QUESTION: real dx_root/dx_node layout + ext4 hash algorithm. Next step:
    fetch Linux fs/ext4/ext4.h + fs/ext4/namei.c (WebFetch torvalds/linux master,
    or `apt-get source linux`/e2fsprogs) to pin the layout and hash; re-run the
    analyzer against the pinned layout; extract (name -> hash) constraints.
- Host-side unit-test loop verified: `cargo test -p fs --target x86_64-unknown-linux-gnu`
  compiles and runs fs on host (#![no_std]+alloc; default features pull only vfs+spin;
  kernel deps are optional). Precedent: #[cfg(test)] in fs/src/gpt.rs, fs/src/policy.rs.
  Use for RED-GREEN on htree fixes; QEMU e2e for interop.
- Policy ruling pending for next session: should Serix ever WRITE indexed dirs
  (Linux-compatible creation+split is large scope) or only READ them? Leaning:
  read-only HTree support (correct parse/lookup/readdir of Linux-created indexed
  dirs) + remove the create_htree_index call from ext4d mkdir (keep Serix dirs
  linear — valid ext4, e2fsck-clean, Linux-readable). Ledger the ruling when made.
- Phase 2 remaining after HTree: JBD2 journal replay (fs/src/ext4/journal.rs has
  Journal/JournalTransaction/recover scaffolding, 545 lines, checksums TODO),
  Linux image interop testing, e2fsck validation on fixtures.