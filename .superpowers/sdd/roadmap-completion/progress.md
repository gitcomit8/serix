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

## Phase 2 session 3 (2026-12-26) — TOOLS BLOCKED; analysis + ruling only

Session constraint: the auto-mode safety check did not run for this session.
Bash is denied except trivial read-only commands (ls, echo); git, grep, cargo,
mkfs, QEMU denied. WebFetch denied. Agent dispatch denied. Read/Write/Edit work.
NO code changed, NO tests run, NO commits this session. Ground-truth fetch
(Linux ext4.h/namei.c) deferred to session 4 with working tools.

### Ruling (Phase 2 HTree policy)
Ruling: HTree support is READ-ONLY in Serix — correct parse/lookup/readdir of
Linux-created indexed dirs — and Serix STOPS WRITING indexed dirs: remove the
create_htree_index call from ext4d mkdir (ext4d/src/main.rs:499-508) so all
Serix-created dirs stay linear. Linux-compatible indexed-dir creation+split is
OUT OF SCOPE unless Ayaan rules otherwise. — Why: the current create_htree_index
writes a structurally invalid header (placeholder hash 0, leaf-block offset
disagrees with its own parser, parent=0), so every Serix mkdir produces a dir
that e2fsck/Linux would reject or misread; lookups only survive via the linear
fallback in dir::lookup_in_dir. Linear dirs are valid ext4, e2fsck-clean, and
readable by Linux; Serix dirs are small (userland test dirs), so O(n) lookup is
fine. Writing correct indexed dirs requires hash-tree splitting, limit
maintenance, and journal integration — large scope with no userland need yet.
— Cost if wrong: if Serix ever needs to create large indexed dirs (interop with
big Linux trees), creation must be implemented later; read path is unaffected.

### Verified defects in fs/src/ext4/htree.rs (read this session, no execution)
1. hash_name() is NOT the ext4 algorithm. It uses `hash += ch << (hash % 8)` with
   constants 0x752f65ab/0x1e0595c9/0xc70f6907 and masks to 2/4/6/8 bits by
   "hash_version". Real ext4 dir_index hashes (from Linux fs/ext4/namei.c):
   - DX_HASH_LEGACY (0): the old ext2 linear-ish hash (constants above are from
     that lineage but the shift/mask logic differs).
   - DX_HASH_HALF_MD4 (1): half-MD4 (RFC 1320 MD4, first 32 bits of state after
     processing the name) — requires an MD4 core (~100 lines).
   - DX_HASH_TEA (2): Tea/XXTEA-style custom hash (ext4 tea_hash) — simple.
   Modern mkfs.ext4 defaults to half_md4 or tea (VERIFY which; e2fsprogs default
   hash_algo). Serix must dispatch on the on-disk hash_version, not assume 8.
2. parse_dx_root offsets are wrong. Real dx_root (Linux ext4.h, VERIFY):
   0-3 parent(4) | 4-7 reserved_zero(4) | 8 hash_version(1) | 9 info_length(1)
   | 10-11 entries(2) | 12-13 depth(2) | 14.. info struct (info_length bytes,
   normally 8: hash_version, reserved, info_length, depth/limit, reserved)
   | then dx_entry array (8 bytes each: hash(4) LE, block(4) LE).
   Current code reads hash_version@8 (ok), info_len@9 (ok), entries@10 (ok),
   but treats dir_info as 12 bytes (@14) and reads the leaf from
   {block@header_size} where header_size=12+info_len — i.e. it reads the FIRST
   dx_entry's hash field as a block number. The first entry's block field is at
   header_size+4, not header_size. Writer/parser mismatch confirmed.
3. parse_dx_node is internally inconsistent: reads hash_version@4/info_len@5/
   entries@6-7 in one place, then re-reads info_len as u16@[5,6] in
   traverse_index_block (line 416) — garbage. Real dx_node: 0-3 reserved_zero |
   4 hash_version | 5 info_length | 6-7 entries | 8-9 depth | 10.. info | entries.
   (VERIFY dx_node has no parent field — dx_root does.)
4. traverse_index_block search logic: picks entry with `entry_hash <= target &&
   entry_hash < best_hash` starting best=u32::MAX — that picks the SMALLEST hash
   <= target, correct direction, but it re-reads info_len/entries from the wrong
   offsets and recurses by re-parsing the child as dx_node to decide leaf vs
   index (a leaf block is a plain dir block; parsing it as dx_node is wrong).
   Real traversal: each level's entry[i].block points to the next-level block;
   descent ends when depth==0 reaches a leaf dir block. The root's FIRST entry
   is special in Linux (points at the first block of the tree; VERIFY semantics
   in dx_probe — I recall the root entry[0] block is used as the starting point
   and its hash is the minimum).
5. create_htree_index (to be REMOVED from ext4d per ruling): writes parent=0
   (should be the real parent ino), hash=0 placeholder, leaf offset disagrees
   with parser, and overwrites the first block losing "."/".." handling.
6. dir.rs readdir (lines 100-137) linearly scans ALL blocks including the
   dx_root block, misparsing the header as entries (header bytes can look like
   entries with ino!=0). For indexed dirs it must walk the dx tree: read leaves
   via dx_entry blocks, skip the dx_root block itself. "."/".." live in leaf
   blocks (VERIFY which leaf).
7. dir.rs lookup_in_dir falls back to linear scan when htree lookup returns
   None — for a REAL indexed dir this silently rescans the dx_root block and
   can produce false negatives/positives. Once htree parse is correct, a miss
   in the tree is authoritative; keep the linear fallback ONLY for non-indexed
   dirs (gate on inode INDEX_FL flag, not on parse success).

### Block 4417 hexdump decode (from session-2 ledger data; reinterpretation)
Scanner found "."(ino13,rec12)/".."(ino2,rec1012?) at offsets 0/12 and 10 u32
words at @24: 00000000 01080000 7b000400 01000000 467b5d33 03000000 66d5fa79
02000000 12ef7dbc 04000000.
- If @24 begins a dx_entry array: pairs (hash,block) = (0,0x801=2049),
  (0x4007b,1), (0x335d7b46,3), (0x79fad566,2), (0xbc7def12,4). Blocks 1-4 do
  NOT match the dir extents 4417-4421, so either the array starts elsewhere,
  the pairing is (block,hash), or the scanner read the wrong block/offset.
- The "."(13)/".."(2) parse at offset 0 contradicts a dx_root (offset 0-3 is
  parent=2, not the dir's own ino 13). Most likely the scanner misread (wrong
  block or offset) OR block 4417 is a LEAF block (leaves hold . and .. plus
  hashed entries) and the true dx_root is elsewhere. NOTE: extents say logical
  0 -> physical 4417, and logical block 0 of an indexed dir IS the dx_root, so
  the scanner probably read a different sector. RECREATE the image and hexdump
  block 4417 directly (od/debugfs) before trusting either parse.
- debugfs listing in hash order confirms a real dx structure exists; libext2fs
  traverses it correctly. Ground truth for (name -> hash) can be extracted with
  a corrected analyzer once the layout is pinned.

### Journal note (Phase 2 follow-on, NOT started)
fs/src/ext4/journal.rs JournalSuperblock is a FABRICATED simplified format
(j_magic 0xFF0FBDFF, j_head/j_tail/j_free/j_start/j_size/j_sequence/j_state),
NOT real JBD2. Real JBD2 on-disk format (Linux include/linux/jbd2.h +
fs/jbd2/journal.c): journal superblock block with j_batch, j_first, j_errno,
j_barrier... ; descriptors (jbd2_journal_block_header: h_magic 0xC074F10F,
h_blocktype JBD2_DESCRIPTOR_BLOCK=4/JBD2_COMMIT_BLOCK=5, h_sequence), commit
blocks, and recovery via the journal superblock's j_catalog/j_sequence. The
current scaffolding will NOT replay Linux journals. Next phase must fetch
fs/jbd2/journal.c + include/linux/jbd2.h and either implement real replay or
keep Serix journaling internal-only (never claim crash-consistency with Linux
JBD2 without it). Ledger for session 5+.

### Next-session task plan (session 4, needs working Bash/WebFetch)
1. Ground truth: WebFetch torvalds/linux master fs/ext4/ext4.h (dx_root/dx_node/
   dx_entry/dir-info structs + DX_HASH_* values) and fs/ext4/namei.c (dx_probe
   traversal, hash functions: legacy/half_md4/tea bodies, root entry[0]
   semantics). Fallback: apt-get source e2fsprogs (lib/ext2fs/ext2fs.h,
   dir_info handling) or read local /usr/include/ext2fs/*.h. Pin the layout in
   this ledger VERBATIM before writing code.
2. Recreate ground-truth image: mkfs.ext4 -F -b 1024 -O dir_index on 64MiB;
   sudo loop mount; mkdir /indexed; 60 files ~46 chars; e2fsck -fy; debugfs
   confirm hash-order listing; hexdump block of /indexed inode's logical block 0
   (find via extent tree) and dump the dx_root; extract (name->hash) pairs to
   validate the hash implementation against real Linux hashes.
3. TDD RED: host tests in fs/src/htree (cargo test -p fs --target
   x86_64-unknown-linux-gnu): hash_name against known Linux hashes (from step 2
   pairs + hardcoded vectors), parse_dx_root/parse_dx_node against a captured
   real dx_root block, tree traversal against a captured multi-level tree,
   readdir over indexed dir. Watch each fail.
4. GREEN: rewrite htree.rs parse/traverse/readdir-support + hash dispatch
   (half_md4/tea/legacy); fix dir.rs lookup_in_dir gating (INDEX_FL) and readdir
   (walk leaves for indexed dirs); remove create_htree_index call from ext4d
   mkdir (keep function? rule: delete create_htree_index + maybe_convert_to_htree
   entirely since Serix never writes indexed dirs — or keep read-only helpers;
   prefer DELETE the write path, keep parse/traverse). cargo test green.
5. e2e: build Linux-created image with indexed dirs, attach as data disk in
   QEMU, boot Serix, verify ls/lookup/cat inside indexed dirs via rsh/volumetest.
6. Regression: make iso; bash scripts/boot-smoke.sh serix.iso /tmp/bs.log 120;
   python3 scripts/userland-smoke.py (must stay 14 PASS).
7. Atomic commits per layer (fs parse, fs hash, ext4d mkdir removal, docs),
   conventional format, NO co-author tags, hard tabs, 100-col.
### GROUND TRUTH PINNED (session 3 cont., tools restored) — hash VERIFIED 60/60

Fetched torvalds/linux master fs/ext4/{ext4.h,namei.c,namei.h,hash.c} to /tmp/gt/.
Authoritative: namei.h (dx structs), namei.c (dx_probe), hash.c (hashes), ext4.h (DX_HASH_*).

**On-disk layout (verbatim namei.h):**
- dx_root: fake dot dirent 12B (@0, ino=dir's own ino, rec_len=12, nlen=1, ".."),
  fake dotdot dirent 12B (@12, ino=parent, rec_len=blocksize-12 at init, nlen=2),
  info @24 8B {reserved_zero u32, hash_version u8, info_length u8=8,
  indirect_levels u8, unused_flags u8}, entries[] @32.
- dx_node: fake dirent 8B (@0), entries[] @8.
- dx_entry {hash le32, block le32}; dx_get_block masks 0x0fffffff.
- dx_countlimit {limit le16, count le16} OVERLAYS entries[0] (header slot).
  Real entries entries[1..count]; valid slots entries[0..count-1] (header slot
  = lowest range, implicit hash 0, its block field = pointer). dx_init_root:
  dx_set_block(entries,1); dx_set_count(entries,1) -> header slot = leaf 1.
- dx_root_limit = (bsz-12-12-info_len-[8 if csum])/8; dx_node_limit =
  (bsz-8-[8 if csum])/8.
- DX_HASH: LEGACY=0, HALF_MD4=1, TEA=2, +3 for _UNSIGNED variants (3,4,5),
  SIPHASH=6 (fscrypt-only; Serix rejects). Effective hv = on-disk hv +
  s_hash_unsigned(sb) when hv <= 2.

**Traversal (dx_probe namei.c:630-770):** binary search slots entries[1..count]
for last with hash <= target; at = p-1 (may be header slot). block =
dx_get_block(at); if ++level > indirect_levels -> block is LEAF (dirblock);
else read dx_node at block, entries = ((dx_node*)data)->entries, repeat.
readdir (ext4_htree_fill_tree): "."/".." come from the dx_root block's fake
dirents; leaves iterated in slot order 0..count-1 (recursive for levels).
Leaves contain only real entries.

**Hash (hash.c, VERIFIED against image: 60/60 names match htree_dump):**
- Seed: superblock s_hash_seed[4] @0xEC (16B); if ANY word nonzero it REPLACES
  the MD4 IV {0x67452301,0xefcdab89,0x98badcfe,0x10325476}. s_def_hash_version
  @0xFC. gt.img seed = [0x2cf704cf,0x9b438e36,0xe94f76bc,0x7615bbef],
  def_hash_version=1.
- half_md4: 32B chunks via str2hashbuf_signed (BE words; first 3 bytes of each
  full word zero-ext per byte, 4th sign-ext; tail word = len-pad + sign-ext
  bytes; pad-fill), K1=0 K2=0o13240474631 K3=0o15666365641 (SHA-1 consts),
  MD4 F/G/H rounds 3/7/11/19 etc; hash=buf[1], minor=buf[2].
- tea: 16B chunks, TEA_transform 16 rounds DELTA=0x9E3779B9; hash=buf[0],
  minor=buf[1].
- legacy: dx_hack_hash hash0=0x12a3fe2d hash1=0x37abe8f9, hash = hash1 +
  (hash0 ^ (char*7152373)), if bit31 hash -= 0x7fffffff, return hash0<<1.
- Final: hash &= ~1; if hash == 0xFFFFFFFE -> 0x7FFFFFFE<<1 (=0xFFFFFFFC).
- Unsigned variants: str2hashbuf_unsigned (all bytes zero-ext) — identical for
  ASCII; differs only for bytes >= 0x80.
- C reference harness (validated): /tmp/gt2/ref.c — KEEP REGENERATING (tmp
  cleanup eats binaries; source regenerable from hash.c lines 15-200 + main).

**Block 4417 MYSTERY SOLVED:** scanner saw the FAKE dot/dotdot dirents (ino 13
and 2) at @0/@12 — dx_root overlays them; dotdot rec_len=1012 (=blocksize-12,
set at init) made the scanner think ".." spanned the block. @24 info: hv=1,
info_len=8, indirect=0, flags=0. @32: limit=123 ((1024-12-12-8-8)/8, csum on),
count=4, header block=1. Entries: 0x335d7b46->3, 0x79fad566->2, 0xbc7def12->4.
debugfs htree_dump <13> is the authoritative tree dumper (shows per-name
hash-minorhash). 4 leaves (logical 1-4) = extents 4418-4421.

**Session-3 ruling (supersedes session-3 read-only ruling detail):** keep the
session-3 ruling (read-only HTree + remove create_htree_index from ext4d
mkdir). Additionally: Serix must read s_hash_seed from the superblock (add to
Superblock parse @0xEC) — lookups on seeded images fail without it. SIPHASH
(6) dirs: reject lookup with a clear error (needs fscrypt; out of scope).

### Next work (TDD, tools now available)
1. RED: fs unit tests (cargo test -p fs --target x86_64-unknown-linux-gnu):
   hash vectors (60 gt pairs subset + edge cases via /tmp/gt2/ref), dx_root/
   dx_node parse from captured block-4417 bytes, binary-search slot selection.
2. GREEN: rewrite htree.rs (hash dispatch legacy/half_md4/tea signed+unsigned,
   dx parse, probe, leaf scan); superblock s_hash_seed; dir.rs INDEX_FL-gated
   lookup + dx-aware readdir; remove create_htree_index/maybe_convert_to_htree
   and ext4d mkdir call.
3. e2e: Linux image (gt.img has /indexed) as data disk in QEMU; ls/lookup/cat.
4. Regression: make iso; boot-smoke; userland-smoke 14 PASS.

### Phase 2 HTree implementation (session 4) — GREEN unit layer + e2e-exposed OOM bug
- htree.rs rewritten to Linux ground truth; 11/11 host tests green
  (cargo test -p fs --target x86_64-unknown-linux-gnu). Hash vectors re-validated
  against the C reference (ref.c): test-literal transcription bugs found and fixed
  (62 v's -> 64 v's; 63 u's -> 65 u's); entries-fit validation corrected
  (countlimit lives INSIDE slot 0: array = count*8 from entries_off, no +4).
- Superblock parses hash_seed @0xEC + hash_unsigned (s_flags @0x160 bit 1);
  format.rs fake() gets zero defaults; inode.rs adds EXT4_INODE_INDEX=0x1000;
  dir.rs gates lookup/readdir on the flag (no linear fallback for indexed dirs).
- ext4d mkdir: create_htree_index call removed (ruling: Serix dirs stay linear).
- E2E (Linux-created 60-file /indexed dir, journal-less, as data disk):
  `ls /mnt/indexed` KILLS ext4d (SYS_EXIT -1, silent panic handler).
  Root cause (host paginate repro, /tmp/gt2/repro): ext4d 64 KiB BUMP allocator
  (never frees) + kernel_stub paginates MSG_READDIR 2 entries/page (128 B payload,
  43 B/entry) + ext4d rebuilds the FULL 60-entry Vec per page + Inode::read
  heap-allocates a 1 KiB block buffer per entry (inode.rs read_block_bytes).
  First page alone burns ~62 KiB -> alloc null -> panic. PRE-EXISTING for linear
  dirs too (volumetest never listed >8 entries); HTree e2e is the first trigger.
- Ruling: fix = paged readdir (readdir_page skip/limit) + stack block buffers
  (read_block_into, [u8;4096]; bsz<=4096 guaranteed by log_block_size<=2) in
  inode.rs + htree walk, threaded iteratively (single buffer, slot extracted
  before overwrite) - NOT a linked_list_allocator swap (Ring-3 init-order hazard,
  unbounded per-message churn stays). — Why: keeps the daemon's deterministic
  bump-heap design; bounds per-message heap at ~few hundred bytes. — Cost if
  wrong: large dirs still re-walk per page (O(n^2/limit) CPU); a real allocator
  may still be wanted later for other daemons.
- Ruling: readdir_page paging semantics proven by the QEMU e2e (60-entry indexed
  dir: ls full listing, cat lookup, ENOENT) rather than a new synthetic-extent
  host test — the scaffolding cost buys only plumbing coverage; the real failure
  (heap exhaustion under guest conditions) is only reproducible end-to-end.
  Pre-fix RED: guest crash + paginate repro; post-fix GREEN: paginate completes,
  e2e passes. — Cost if wrong: paging regressions in fs-only CI would slip.

### OOM fix completion + traversal clobber bug (session 4 cont.)

- `readdir_page(skip, limit)` added to fs/src/ext4/dir.rs (indexed: for_each_leaf_entry
  with seen/skip/limit; linear: single stack [u8;4096] reused per block). ext4d
  MSG_READDIR switched from full `readdir` + re-slice to `readdir_page(..., skip, 8)`.
- RED #2 (new bug exposed by paginate repro): `for_each_leaf_entry` enumerated only 20
  of 60 entries. Root cause: shared `buf` clobber — after slot 0's leaf read into buf,
  slot 1's `dx_slot(&buf, ...)` read dirent bytes as index entries -> garbage block ->
  walk aborted. Ground truth via debugfs htree_dump: dx_root count=3, slots {b1,b3,b2},
  leaf b1 = 20 entries (matches the truncation exactly).
- Fix: Level gains `logical` (its own block); re-read parent block on pop AND after each
  leaf scan (depth-0 trees never pop, so both paths needed).
- GREEN: dbgpage probe 60/60 entries, all skip windows correct (skip=20 -> name_16 =
  start of leaf b3 per debugfs); paginate repro PAGINATION COMPLETE at skip=60,
  heap 14758/65536 (was: crash at 64930); fs suite 11/11; clippy: no new warning
  classes (dir.rs div_ceil/collapsible-if match pre-existing readdir patterns at :82/:133);
  rustfmt --check clean on htree.rs + dir.rs.
- Task HTree-OOM: Ruling: device-level walk verified via out-of-tree repro binaries
  (dbgpage/paginate against the Linux image) rather than an in-crate synthetic-extent
  test — same class as the paging ruling; extent scaffolding in-crate buys no new
  coverage the repro lacks — cost if wrong: a future extent-layer refactor could
  regress multi-leaf walks without a unit test catching it (mitigation: e2e asserts
  all 60 names in CI-able QEMU runs).
- RED #3 (e2e #1 after OOM fix): ext4d segfaulted (status 139, RIP in
  Inode::read_block_into) on `ls /mnt/indexed`. Diagnosis: USER_STACK_SIZE is
  16 KiB (kernel/src/process.rs:25); the paged readdir nested three 4 KiB stack
  buffers (readdir_page + for_each_leaf_entry + per-entry Inode::read in
  ftype_of) ≈ 12.5 KiB + dispatch frames -> stack overflow. Host repro could
  not catch it (8 MiB host stack).
- Fix: classify entries from the on-disk dirent file_type byte instead of
  re-reading each child inode. scan_leaf_dirents and for_each_entry now pass
  file_type (byte 7) through their callbacks; dir.rs maps it via vfs_type_of
  (EXT4_FT_DIR -> Directory, else File). Nested 4 KiB frames drop from three
  to two (indexed) / one-plus-walk (linear); worst nesting ≈ 8.5 KiB < 16 KiB.
- Task HTree-STACK: Ruling: EXT4_FT_UNKNOWN (0) dirents classify as File with
  no Inode::read fallback — the fallback would re-nest the 4 KiB frame and
  reintroduce the overflow; mkfs.ext4, e2fsck and Serix add_entry all set the
  byte, so well-formed filesystems never hit it — cost if wrong: a directory
  entry written with ft=0 by a non-conforming tool shows as a file in ls
  (cosmetic; e2fsck would flag the dirent).
- Unit tests updated for the new callback arity; leaf_scan test now asserts the
  file_type byte is plumbed (found[i].1 == 1). fs suite 11/11 green after the
  change; dbgpage 60/60; paginate COMPLETE.
- E2E #3: PASS. Linux-created 64M GPT image (-b 1024, dir_index, no journal) as
  serix.data=/dev/sda1: `ls /mnt` shows indexed; `ls /mnt/indexed` lists all 60
  names (hash order); `cat name_20.../name_60...` return content-20/content-60;
  missing file -> ENOENT, no crash. (E2E #2 failed only on a harness bug: the
  sendkey map lacked "_" -> shift-minus; guest decoding verified correct at
  keyboard/src/lib.rs:134. Note: scripts/userland-smoke.py keyboard() has the
  same gap - latent, no current test types underscores.)
- HTree task: complete (tests: cargo test -p fs --target x86_64-unknown-linux-gnu
  -> exit 0, "11 passed"; e2e /tmp/gt2/e2e.py -> "E2E PASS" against Linux-created
  dir_index image; scripts/boot-smoke.sh serix.iso -> exit 0 (rsh prompt);
  scripts/userland-smoke.py -> exit 0, 14 PASS / 0 FAIL).

## Phase 2 — internal JBD2 replay and Linux fixtures (2026-12-27)

Resumed at the HTree ledger tip. The data path runs through ext4d volume
discovery before readiness, then the kernel proxy and volume-tagged IPC.
The old live mount rejected journal inode 8 and needs_recovery. The old
writer serialized inode numbers as targets and the private little-endian
superblock could not describe a Linux transaction.

**Reproduction and format ruling.** The historical journal note is superseded.
Checked Linux include/linux/jbd2.h, fs/jbd2/journal.c (journal_tag_bytes),
fs/jbd2/recovery.c and https://docs.kernel.org/filesystems/ext4/journal.html.
Headers use big-endian 0xc03b3998, descriptor 1, commit 2, v2 superblock 4
and revoke 5. s_start and s_sequence identify the first live transaction.
Map journal blocks through inode 8's extents. Never infer an offset after
the inode table. The Serix formatter now advertises a journal-free image.

- Baseline: 11 host tests passed. On an unmounted 62 MiB image with
  `mkfs.ext4 -b 1024 -O ^64bit,^metadata_csum`, write an old file, then run
  `debugfs -w -f -` with jo, jw -b HOME NEW, jc. Confirm the descriptor and
  commit with `debugfs -R logdump`. A disposable GPT copy selected at boot
  reached the shell but cat of test_file failed with "not found".
  The executable reproduction lives in scripts/journal-smoke.py (fixture,
  compare, cases and guest_check). Each test uses a fresh temporary directory.
- The first host run refused the zero-filled tag UUID from debugfs. Linux
  replay restored the committed bytes. Accept that encoding for internal
  journal tags and still require the journal superblock UUID to match.
  Linux 4 KiB fixtures split the journal into three extents, so resolve
  initialized inline extents individually. The initial 64-bit refusal test
  unwrapped an absent superblock in the host adapter. Fixed the adapter.
- `cargo test -p fs --target x86_64-unknown-linux-gnu` passed all 11 unit
  tests. The additional ignored integration test needs disposable images.
  `python3 scripts/journal-smoke.py` runs it explicitly, compares debugfs
  contents and indexed entries with `e2fsck -fy -E journal_only` on a sibling
  copy, and remounts without additional writes. Committed and incomplete
  transactions, committed and incomplete revokes, a later rewrite, log wrap,
  escaped magic, and synthesized v2/v3 checksum transactions passed.
- Corrupt headers, tags, targets, feature bits and checksum failures refused
  recovery with zero writes. Linux 64bit, metadata_csum and fast_commit
  fixtures remained byte-identical. Failed writes at the home block,
  journal reset and filesystem clean marker all recovered on retry.
- `make iso data` rebuilt the release kernel, ext4d and ISO. After the initial
  guest reproduction, `python3 scripts/journal-smoke.py --guest` passed nine
  QEMU boots on disposable GPT copies. Two boots per block size (1024, 2048,
  4096) read replayed content and listed 60/60 indexed entries exactly once.
  Guest writes left recovered bytes intact. Incomplete and revoked transactions
  retained old bytes. A corrupt control block left the optional image unchanged
  while the live shell booted. Underscores use shift-minus.
- After QEMU exited, extracted the partition and checked `e2fsck -fn`.
  All five passes completed with exit 0. Separate recovered copies checked
  with `e2fsck -fy` required **no repairs**. Linux journal recovery on the
  reference copies was expected. Fixture creation uses `e2fsck -fyD` to
  construct the indexed directory before injecting log records.
- Boot smoke reached all checkpoints and the shell prompt in five seconds.
  Commands: `scripts/boot-smoke.sh serix.iso boot-smoke.log 120` and
  `python3 scripts/userland-smoke.py`. Both exited 0.
  Userland smoke passed 14/14, including 50 launches on one and four CPUs,
  recovery, mount isolation, writable journal-free data and daemon failure.

**Limits.** See ext4d/README.md. Journaled data is exposed read-only after
recovery. The live root stays journal-free. The two reusable block buffers,
512 records, four inline extents and 64-group ceiling bound daemon memory.
The tests use constructed transactions and injected I/O failures. Physical
power loss, broad malformed-metadata stress, deeper extent trees, superblock
targets and general Linux feature coverage remain open. The next independent
roadmap task is Phase 3 NVMe timeout fault injection.

Signed development commits:

- cd6acd7 fix(virtio): negotiate write-through for ordered block recovery
- a929867 feat(fs): recover committed internal JBD2 transactions before read-only data mounts
- f21db56 test(fs): compare disposable journal recovery with Linux and repeated QEMU mounts
- 21a3ef9 test(fs): assert zero writes on unsupported Linux images and check for repairs
