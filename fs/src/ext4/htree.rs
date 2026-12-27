/*
 * ext4/htree.rs - HTree (dx) Directory Index - READ-ONLY support
 *
 * Parses, looks up, and walks HTree-indexed directories created by Linux.
 * Serix does NOT create indexed directories (SDD ruling: linear dirs are
 * valid ext4, e2fsck-clean, and Linux-readable; indexed creation+split is
 * out of scope). The old create_htree_index writer is removed.
 *
 * On-disk layout (Linux fs/ext4/namei.h, pinned 2026-12-26):
 *   dx_root: fake dot dirent (12B @0) + fake dotdot dirent (12B @12)
 *            + info @24 (8B: reserved_zero u32, hash_version u8,
 *            info_length u8, indirect_levels u8, unused_flags u8)
 *            + entries[] @24+info_length.
 *   dx_node: fake dirent (8B @0) + entries[] @8.
 *   entries[0] is the header slot: its first 4 bytes hold dx_countlimit
 *   {limit le16, count le16}; its block field points at the lowest hash
 *   range. Real entries are entries[1..count]; valid slots are
 *   entries[0..count-1], slot 0 having implicit hash 0.
 *   dx_entry: hash le32 @0, block le32 @4; block masked 0x0fffffff.
 *
 * Hash algorithms (Linux fs/ext4/hash.c, validated 60/60 against a
 * Linux-created image via debugfs htree_dump):
 *   DX_HASH_LEGACY(0)/HALF_MD4(1)/TEA(2), plus _UNSIGNED(+3) variants;
 *   SIPHASH(6) needs fscrypt and is rejected. The superblock hash seed
 *   (s_hash_seed @0xEC) replaces the MD4/Tea IV when any word is nonzero.
 */

extern crate alloc;
use super::extent;
use super::inode::Inode;
use super::superblock::Superblock;
use crate::BlockDev;

/* ------------------------------------------------------------------ */
/*  Constants (Linux fs/ext4/ext4.h)                                  */
/* ------------------------------------------------------------------ */

/* Legal on-disk hash_version values */
pub const DX_HASH_LEGACY: u8 = 0;
pub const DX_HASH_HALF_MD4: u8 = 1;
pub const DX_HASH_TEA: u8 = 2;
pub const DX_HASH_SIPHASH: u8 = 6;

/* Effective versions: on-disk value + s_hash_unsigned (0 or 3). */
pub const DX_HASH_LEGACY_UNSIGNED: u8 = 3;
pub const DX_HASH_HALF_MD4_UNSIGNED: u8 = 4;
pub const DX_HASH_TEA_UNSIGNED: u8 = 5;

/* dx_root geometry */
const DX_ROOT_ENTRIES_BASE: usize = 24; /* after fake dot + dotdot */
const DX_NODE_ENTRIES_OFFSET: usize = 8; /* after fake dirent */
const DX_ENTRY_SIZE: usize = 8;
const DX_BLOCK_MASK: u32 = 0x0fff_ffff;
const HTREE_EOF_32BIT: u32 = 0x7fff_ffff;
const TEA_DELTA: u32 = 0x9e37_79b9; /* ------------------------------------------------------------------ */
/*  ext4 directory hash (Linux fs/ext4/hash.c)                        */
/* ------------------------------------------------------------------ */

/*
 * str2hashbuf - pack name bytes into 32-bit words (BE order).
 * Signed variant: the 4th byte of each full word and all tail bytes
 * sign-extend, while the first three bytes of a full word are
 * zero-extended per byte -- ported exactly as the kernel does it.
 */
fn str2hashbuf(msg: &[u8], num: usize, unsigned: bool, out: &mut [u32; 8]) {
	let orig_len = msg.len();
	let mut pad = orig_len as u32;
	pad |= pad << 8;
	pad |= pad << 16;
	let mut len = if orig_len > num * 4 {
		num * 4
	} else {
		orig_len
	};
	let mut off = 0usize;
	let mut n = num as isize;
	let mut oi = 0usize;
	while len >= 4 && oi < out.len() {
		let val = if unsigned {
			((msg[off] as u32) << 24)
				| ((msg[off + 1] as u32) << 16)
				| ((msg[off + 2] as u32) << 8)
				| (msg[off + 3] as u32)
		} else {
			((msg[off] as u32) << 24)
				.wrapping_add((msg[off + 1] as u32) << 16)
				.wrapping_add((msg[off + 2] as u32) << 8)
				.wrapping_add(msg[off + 3] as i8 as u32)
		};
		out[oi] = val;
		oi += 1;
		off += 4;
		len -= 4;
		n -= 1;
	}
	let mut val = pad;
	for i in 0..len {
		let b = if unsigned {
			msg[off + i] as u32
		} else {
			msg[off + i] as i8 as u32
		};
		val = b.wrapping_add(val << 8);
	}
	n -= 1;
	if n >= 0 && oi < out.len() {
		out[oi] = val;
		oi += 1;
		n -= 1;
	}
	while n >= 0 && oi < out.len() {
		out[oi] = pad;
		oi += 1;
		n -= 1;
	}
}

/* Basic cut-down MD4 transform; returns the "most hashed" word buf[1]. */
fn half_md4_transform(buf: &mut [u32; 4], inp: &[u32; 8]) -> u32 {
	/* MD4 F/G/H; G's disjoint-bits sum equals its bitwise OR. */
	let f = |x: u32, y: u32, z: u32| z ^ (x & (y ^ z));
	let g = |x: u32, y: u32, z: u32| (x & y).wrapping_add((x ^ y) & z);
	let h = |x: u32, y: u32, z: u32| x ^ y ^ z;
	const K1: u32 = 0;
	const K2: u32 = 0o13_240_474_631; /* 0x5a827999 */
	const K3: u32 = 0o15_666_365_641; /* 0x6ed9eba1 */
	let mut a = buf[0];
	let mut b = buf[1];
	let mut c = buf[2];
	let mut d = buf[3];
	macro_rules! round {
		($fn:expr, $ai:literal, $bi:literal, $ci:literal, $di:literal, $x:expr, $s:literal) => {{
			let vars = [&mut a, &mut b, &mut c, &mut d];
			let nb = *vars[$bi];
			let nc = *vars[$ci];
			let nd = *vars[$di];
			let nv = *vars[$ai];
			*vars[$ai] = nv
				.wrapping_add($fn(nb, nc, nd).wrapping_add($x))
				.rotate_left($s);
		}};
	}
	/* Round 1 */
	round!(f, 0, 1, 2, 3, inp[0].wrapping_add(K1), 3);
	round!(f, 3, 0, 1, 2, inp[1].wrapping_add(K1), 7);
	round!(f, 2, 3, 0, 1, inp[2].wrapping_add(K1), 11);
	round!(f, 1, 2, 3, 0, inp[3].wrapping_add(K1), 19);
	round!(f, 0, 1, 2, 3, inp[4].wrapping_add(K1), 3);
	round!(f, 3, 0, 1, 2, inp[5].wrapping_add(K1), 7);
	round!(f, 2, 3, 0, 1, inp[6].wrapping_add(K1), 11);
	round!(f, 1, 2, 3, 0, inp[7].wrapping_add(K1), 19);
	/* Round 2 */
	round!(g, 0, 1, 2, 3, inp[1].wrapping_add(K2), 3);
	round!(g, 3, 0, 1, 2, inp[3].wrapping_add(K2), 5);
	round!(g, 2, 3, 0, 1, inp[5].wrapping_add(K2), 9);
	round!(g, 1, 2, 3, 0, inp[7].wrapping_add(K2), 13);
	round!(g, 0, 1, 2, 3, inp[0].wrapping_add(K2), 3);
	round!(g, 3, 0, 1, 2, inp[2].wrapping_add(K2), 5);
	round!(g, 2, 3, 0, 1, inp[4].wrapping_add(K2), 9);
	round!(g, 1, 2, 3, 0, inp[6].wrapping_add(K2), 13);
	/* Round 3 */
	round!(h, 0, 1, 2, 3, inp[3].wrapping_add(K3), 3);
	round!(h, 3, 0, 1, 2, inp[7].wrapping_add(K3), 9);
	round!(h, 2, 3, 0, 1, inp[2].wrapping_add(K3), 11);
	round!(h, 1, 2, 3, 0, inp[6].wrapping_add(K3), 15);
	round!(h, 0, 1, 2, 3, inp[1].wrapping_add(K3), 3);
	round!(h, 3, 0, 1, 2, inp[5].wrapping_add(K3), 9);
	round!(h, 2, 3, 0, 1, inp[0].wrapping_add(K3), 11);
	round!(h, 1, 2, 3, 0, inp[4].wrapping_add(K3), 15);
	buf[0] = buf[0].wrapping_add(a);
	buf[1] = buf[1].wrapping_add(b);
	buf[2] = buf[2].wrapping_add(c);
	buf[3] = buf[3].wrapping_add(d);
	buf[1]
} /* TEA transform (16 rounds, DELTA = golden ratio constant). */
fn tea_transform(buf: &mut [u32; 4], inp: &[u32; 4]) {
	let mut sum = 0u32;
	let mut b0 = buf[0];
	let mut b1 = buf[1];
	let (a, b, c, d) = (inp[0], inp[1], inp[2], inp[3]);
	for _ in 0..16 {
		sum = sum.wrapping_add(TEA_DELTA);
		b0 = b0.wrapping_add(
			((b1 << 4).wrapping_add(a)) ^ (b1.wrapping_add(sum)) ^ ((b1 >> 5).wrapping_add(b)),
		);
		b1 = b1.wrapping_add(
			((b0 << 4).wrapping_add(c)) ^ (b0.wrapping_add(sum)) ^ ((b0 >> 5).wrapping_add(d)),
		);
	}
	buf[0] = buf[0].wrapping_add(b0);
	buf[1] = buf[1].wrapping_add(b1);
}

/* The old legacy (dx_hack) hash. Signed: chars sign-extend. */
fn dx_hack_hash(name: &[u8], unsigned: bool) -> u32 {
	let mut hash0: u32 = 0x12a3_fe2d;
	let mut hash1: u32 = 0x37ab_e8f9;
	for &ch in name {
		let cv = if unsigned { ch as u32 } else { ch as i8 as u32 };
		let mut hash = hash1.wrapping_add(hash0 ^ cv.wrapping_mul(715_2373));
		if hash & 0x8000_0000 != 0 {
			hash = hash.wrapping_sub(0x7fff_ffff);
		}
		hash1 = hash0;
		hash0 = hash;
	}
	hash0 << 1
}

/*
 * dir_hash - compute the ext4 directory hash of a name.
 *
 * hash_version is the EFFECTIVE version (on-disk value + s_hash_unsigned
 * when the on-disk value <= DX_HASH_TEA). seed is the superblock
 * s_hash_seed; when any word is nonzero it replaces the MD4/Tea IV.
 * Returns (hash, minor_hash); None for unsupported versions (SIPHASH).
 */
pub fn dir_hash(name: &[u8], hash_version: u8, seed: [u32; 4]) -> Option<(u32, u32)> {
	let mut buf = [0x6745_2301u32, 0xefcd_ab89, 0x98ba_dcfe, 0x1032_5476];
	if seed.iter().any(|&w| w != 0) {
		buf = seed;
	}
	let unsigned = matches!(
		hash_version,
		DX_HASH_LEGACY_UNSIGNED | DX_HASH_HALF_MD4_UNSIGNED | DX_HASH_TEA_UNSIGNED
	);
	let (hash, minor) = match hash_version {
		DX_HASH_LEGACY | DX_HASH_LEGACY_UNSIGNED => (dx_hack_hash(name, unsigned), 0),
		DX_HASH_HALF_MD4 | DX_HASH_HALF_MD4_UNSIGNED => {
			let mut off = 0usize;
			let mut len = name.len();
			while len > 0 {
				let mut inp = [0u32; 8];
				let chunk = &name[off..core::cmp::min(off + 32, name.len())];
				str2hashbuf(chunk, 8, unsigned, &mut inp);
				half_md4_transform(&mut buf, &inp);
				off += 32;
				len = len.saturating_sub(32);
			}
			(buf[1], buf[2])
		}
		DX_HASH_TEA | DX_HASH_TEA_UNSIGNED => {
			let mut off = 0usize;
			let mut len = name.len();
			while len > 0 {
				let mut inp = [0u32; 8];
				let chunk = &name[off..core::cmp::min(off + 16, name.len())];
				str2hashbuf(chunk, 4, unsigned, &mut inp);
				let inp4 = [inp[0], inp[1], inp[2], inp[3]];
				tea_transform(&mut buf, &inp4);
				off += 16;
				len = len.saturating_sub(16);
			}
			(buf[0], buf[1])
		}
		_ => return None, /* SIPHASH and garbage: unsupported */
	};
	/* Final masking: clear bit 0; avoid the EOF sentinel. */
	let mut hash = hash & !1u32;
	if hash == HTREE_EOF_32BIT << 1 {
		hash = (HTREE_EOF_32BIT - 1) << 1;
	}
	Some((hash, minor))
} /* ------------------------------------------------------------------ */
/*  dx_root / dx_node parsing                                         */
/* ------------------------------------------------------------------ */

/* Parsed dx_root header (first block of an indexed directory). */
pub struct DxRoot {
	pub hash_version: u8,
	pub info_length: u8,
	pub indirect_levels: u8,
	pub unused_flags: u8,
	pub limit: u16,
	pub count: u16,
	/* Offset of the entries area (= 24 + info_length). */
	pub entries_off: usize,
}

/* Parsed dx_node header (intermediate index block). */
pub struct DxNode {
	pub limit: u16,
	pub count: u16,
	pub entries_off: usize, /* = 8 */
}

fn rd16(b: &[u8], off: usize) -> u16 {
	u16::from_le_bytes([b[off], b[off + 1]])
}

fn rd32(b: &[u8], off: usize) -> u32 {
	u32::from_le_bytes([b[off], b[off + 1], b[off + 2], b[off + 3]])
}

/*
 * parse_dx_root - parse the dx_root header of a directory block.
 *
 * Returns None when the block is not a valid indexed root: hash_version
 * must be a legal on-disk value, info_length sane, flags clear, and the
 * entry area must fit. The fake dot/dotdot dirents are NOT validated
 * deeply (read-only tolerance); e2fsck is the validator of record.
 */
pub fn parse_dx_root(block: &[u8]) -> Option<DxRoot> {
	if block.len() < DX_ROOT_ENTRIES_BASE + 8 {
		return None;
	}
	let hash_version = block[DX_ROOT_ENTRIES_BASE + 4];
	if !matches!(
		hash_version,
		DX_HASH_LEGACY | DX_HASH_HALF_MD4 | DX_HASH_TEA | DX_HASH_SIPHASH
	) {
		return None;
	}
	let info_length = block[DX_ROOT_ENTRIES_BASE + 5];
	if !(8..=64).contains(&info_length) {
		return None;
	}
	let indirect_levels = block[DX_ROOT_ENTRIES_BASE + 6];
	let unused_flags = block[DX_ROOT_ENTRIES_BASE + 7];
	if unused_flags & 1 != 0 {
		/* Linux rejects unimplemented hash flags */
		return None;
	}
	let entries_off = DX_ROOT_ENTRIES_BASE + info_length as usize;
	if block.len() < entries_off + 8 {
		return None;
	}
	let limit = rd16(block, entries_off);
	let count = rd16(block, entries_off + 2);
	if count == 0 || count > limit {
		return None;
	}
	/* The whole entry array must fit in the block. */
	if block.len() < entries_off + count as usize * DX_ENTRY_SIZE {
		return None;
	}
	Some(DxRoot {
		hash_version,
		info_length,
		indirect_levels,
		unused_flags,
		limit,
		count,
		entries_off,
	})
}

/* parse_dx_node - parse a dx_node (intermediate index block) header. */
pub fn parse_dx_node(block: &[u8]) -> Option<DxNode> {
	if block.len() < DX_NODE_ENTRIES_OFFSET + 8 {
		return None;
	}
	let limit = rd16(block, DX_NODE_ENTRIES_OFFSET);
	let count = rd16(block, DX_NODE_ENTRIES_OFFSET + 2);
	if count == 0 || count > limit {
		return None;
	}
	if block.len() < DX_NODE_ENTRIES_OFFSET + count as usize * DX_ENTRY_SIZE {
		return None;
	}
	Some(DxNode {
		limit,
		count,
		entries_off: DX_NODE_ENTRIES_OFFSET,
	})
}

/*
 * dx_slot - read slot `slot` (0 = header slot) of the entry area.
 * Returns (hash, block); slot 0 has implicit hash 0 and its block field
 * is the lowest-range pointer. Block is masked per dx_get_block.
 */
pub fn dx_slot(block: &[u8], entries_off: usize, slot: usize) -> Option<(u32, u32)> {
	let off = entries_off + slot * DX_ENTRY_SIZE;
	if off + DX_ENTRY_SIZE > block.len() {
		return None;
	}
	let hash = if slot == 0 { 0 } else { rd32(block, off) };
	let blk = rd32(block, off + 4) & DX_BLOCK_MASK;
	Some((hash, blk))
}

/*
 * dx_probe_slot - binary search for the last slot with hash <= target.
 *
 * Mirrors Linux dx_probe: search slots 1..count-1; the result is in
 * 0..=count-1 (slot 0 when target is below the first real entry hash).
 * Returns None when count is 0 (Linux fails such lookups).
 */
pub fn dx_probe_slot(block: &[u8], entries_off: usize, count: u16, target: u32) -> Option<usize> {
	if count == 0 {
		return None;
	}
	let mut p = 1isize;
	let mut q = count as isize - 1;
	while p <= q {
		let m = (p + q) / 2;
		let (mh, _) = dx_slot(block, entries_off, m as usize)?;
		if mh > target {
			q = m - 1;
		} else {
			p = m + 1;
		}
	}
	Some((p - 1) as usize)
}

/*
 * scan_leaf_dirents - iterate real dirents in a leaf directory block.
 *
 * Skips empty slots (ino == 0) and the dirent tail (ino == 0, ft 0xDE).
 * The callback receives the on-disk file_type byte (EXT4_FT_*), so callers
 * need not re-read each child inode just to classify the entry - that keeps
 * the stack frame small enough for the 16 KiB daemon stack.
 * Stops early when the callback returns false.
 */
pub fn scan_leaf_dirents<F>(block: &[u8], mut f: F) -> bool
where
	F: FnMut(u32, u8, &[u8]) -> bool,
{
	let mut off = 0usize;
	while off + 8 <= block.len() {
		let ino = rd32(block, off);
		let rec_len = rd16(block, off + 4) as usize;
		let name_len = block[off + 6] as usize;
		let file_type = block[off + 7];
		if rec_len < 8 || off + rec_len > block.len() {
			break;
		}
		if ino != 0 {
			let name = &block[off + 8..off + 8 + core::cmp::min(name_len, rec_len - 8)];
			if !f(ino, file_type, name) {
				return false;
			}
		}
		off += rec_len;
	}
	true
} /* ------------------------------------------------------------------ */
/*  Device-level lookup and traversal                                 */
/* ------------------------------------------------------------------ */

/* Max stack block buffer: mounts cap block_size at 4096 (log_block_size<=2). */
const BLOCK_BUF: usize = 4096;

/* Maximum tree depth Serix descends (Linux EXT4_HTREE_LEVEL = 3). */
const MAX_INDIRECT_LEVELS: u8 = 3;

/* Effective hash version: on-disk hv + s_hash_unsigned offset. */
fn effective_hash_version(root_hv: u8, sb: &Superblock) -> Option<u8> {
	let mut hv = root_hv;
	if hv <= DX_HASH_TEA && sb.hash_unsigned {
		hv += 3;
	}
	if hv == DX_HASH_SIPHASH {
		return None; /* fscrypt-only; unsupported */
	}
	Some(hv)
}

/*
 * lookup_htree - look up `name` in an HTree-indexed directory.
 * Returns the inode number, or None when the name is absent or the tree
 * cannot be parsed / traversed (unsupported hash, corrupt block).
 *
 * One stack block buffer is reused across the descent: each level's slot
 * is extracted before the buffer is overwritten by the child block.
 */
pub fn lookup_htree(
	dev: &dyn BlockDev,
	sb: &Superblock,
	dir_ino: &Inode,
	name: &str,
) -> Option<u32> {
	let first = extent::get_block(dev, sb, &dir_ino.block, 0)?;
	let mut buf = [0u8; BLOCK_BUF];
	if !Inode::read_block_into(dev, sb, first, &mut buf) { return None; }
	let root = parse_dx_root(&buf)?;
	if root.indirect_levels > MAX_INDIRECT_LEVELS {
		return None;
	}
	let hv = effective_hash_version(root.hash_version, sb)?;
	let (target, _) = dir_hash(name.as_bytes(), hv, sb.hash_seed)?;
	let mut entries_off = root.entries_off;
	let mut count = root.count;
	let mut level = 0usize;
	let leaf_logical;
	loop {
		let slot = dx_probe_slot(&buf, entries_off, count, target)?;
		let (_, logical) = dx_slot(&buf, entries_off, slot)?;
		if level >= root.indirect_levels as usize {
			leaf_logical = logical;
			break;
		}
		let phys = extent::get_block(dev, sb, &dir_ino.block, logical)?;
		if !Inode::read_block_into(dev, sb, phys, &mut buf) { return None; }
		let node = parse_dx_node(&buf)?;
		entries_off = node.entries_off;
		count = node.count;
		level += 1;
	}
	let phys = extent::get_block(dev, sb, &dir_ino.block, leaf_logical)?;
	if !Inode::read_block_into(dev, sb, phys, &mut buf) { return None; }
	let name_b = name.as_bytes();
	let mut found = None;
	scan_leaf_dirents(&buf, |_ino, _ft, n| {
		if n == name_b {
			found = Some(_ino);
			false
		} else {
			true
		}
	});
	found
}
/*
 * for_each_leaf_entry - visit every real entry in an HTree-indexed
 * directory, depth-first over the leaves. The callback returns false to
 * stop; the whole traversal then aborts and returns false (used as a
 * signal, e.g. a broken extent chain).
 *
 * Iterative with one stack block buffer and a small per-level state array
 * (at most MAX_INDIRECT_LEVELS+1 deep), so heap use stays limited to what
 * the callback itself allocates.
 */
pub fn for_each_leaf_entry<F>(
	dev: &dyn BlockDev,
	sb: &Superblock,
	dir_ino: &Inode,
	mut f: F,
) -> bool
where
	F: FnMut(u32, u8, &[u8]) -> bool,
{
	let first = match extent::get_block(dev, sb, &dir_ino.block, 0) {
		Some(b) => b,
		None => return false,
	};
	let mut buf = [0u8; BLOCK_BUF];
	if !Inode::read_block_into(dev, sb, first, &mut buf) { return false; }
	let root = match parse_dx_root(&buf) {
		Some(r) => r,
		None => return false,
	};
	if root.indirect_levels > MAX_INDIRECT_LEVELS {
		return false;
	}
	let indirect = root.indirect_levels as usize;
	#[derive(Clone, Copy)]
	struct Level {
		entries_off: usize,
		count: u16,
		slot: u16,
		depth: u8,
		/* Logical block holding this level's contents; needed to re-read
		 * the parent when a child block read clobbered the shared buf. */
		logical: u32,
	}
	let zero = Level {
		entries_off: 0,
		count: 0,
		slot: 0,
		depth: 0,
		logical: 0,
	};
	let mut levels = [zero; MAX_INDIRECT_LEVELS as usize + 2];
	levels[0] = Level {
		entries_off: root.entries_off,
		count: root.count,
		slot: 0,
		depth: 0,
		logical: 0,
	};
	let mut top = 0usize;
	loop {
		if levels[top].slot >= levels[top].count {
			if top == 0 {
				return true;
			}
			top -= 1;
			/* Restore the parent level's block into buf. */
			let phys = match extent::get_block(dev, sb, &dir_ino.block, levels[top].logical) {
				Some(p) => p,
				None => return false,
			};
			if !Inode::read_block_into(dev, sb, phys, &mut buf) { return false; }
			continue;
		}
		let slot = levels[top].slot as usize;
		levels[top].slot += 1;
		let entries_off = levels[top].entries_off;
		let depth = levels[top].depth as usize;
		let (_, logical) = match dx_slot(&buf, entries_off, slot) {
			Some(v) => v,
			None => return false,
		};
		let phys = match extent::get_block(dev, sb, &dir_ino.block, logical) {
			Some(p) => p,
			None => return false,
		};
		if !Inode::read_block_into(dev, sb, phys, &mut buf) { return false; }
		if depth >= indirect {
			if !scan_leaf_dirents(&buf, |ino, ft, name| f(ino, ft, name)) {
				return false;
			}
			/* The leaf read clobbered this level's block; restore it so
			 * the next slot's dx_slot reads index entries, not dirents. */
			let phys = match extent::get_block(dev, sb, &dir_ino.block, levels[top].logical) {
				Some(p) => p,
				None => return false,
			};
			if !Inode::read_block_into(dev, sb, phys, &mut buf) { return false; }
		} else {
			let node = match parse_dx_node(&buf) {
				Some(n) => n,
				None => return false,
			};
			top += 1;
			levels[top] = Level {
				entries_off: node.entries_off,
				count: node.count,
				slot: 0,
				depth: (depth + 1) as u8,
				logical,
			};
		}
	}
}
/*
 * Unit tests -- ground truth from a Linux-created ext4 image
 * (mkfs.ext4 -b 1024 -O dir_index; 60 files; validated against
 *  debugfs htree_dump and verbatim fs/ext4/hash.c).
 */
#[cfg(test)]
mod tests {
	use super::*;

	/* Seed from the ground-truth image superblock (s_hash_seed @0xEC). */
	const GT_SEED: [u32; 4] = [0x2cf7_04cf, 0x9b43_8e36, 0xe94f_76bc, 0x7615_bbef];

	/* Representative subset of the 60 Linux ground-truth pairs
	 * (half_md4 signed, hv=1). Full set validated out-of-tree. */
	const GT_HASHES: &[(&str, u32, u32)] = &[
		(
			"name_8_with_a_long_enough_name.dat",
			0x2c78_9e76,
			0x7b08_1b28,
		),
		(
			"name_9_with_a_long_enough_name.dat",
			0x1bbb_a01a,
			0xf647_465a,
		),
		(
			"name_10_with_a_long_enough_name.dat",
			0x9c41_2a1a,
			0x4509_ebb6,
		),
		(
			"name_12_with_a_long_enough_name.dat",
			0x404c_99b2,
			0x6da3_9ec7,
		),
		(
			"name_14_with_a_long_enough_name.dat",
			0x2a99_add6,
			0x3539_ed8e,
		),
		(
			"name_20_with_a_long_enough_name.dat",
			0x335d_7b46,
			0x453b_8edc,
		),
		(
			"name_21_with_a_long_enough_name.dat",
			0x79fa_d566,
			0x1010_9491,
		),
		(
			"name_29_with_a_long_enough_name.dat",
			0xbc7d_ef12,
			0x0fa5_e4bf,
		),
		(
			"name_60_with_a_long_enough_name.dat",
			0xe950_ddaa,
			0x111d_86f8,
		),
	]; /* Edge cases: (label, name bytes, hash, minor). Generated from the
	 * verbatim kernel hash.c with GT_SEED. */
	const EDGE_HASHES: &[(&str, &[u8], u32, u32)] = &[
		("md4 empty", b"", 0x9b43_8e36, 0xe94f_76bc),
		("md4 a", b"a", 0xf564_e400, 0x0f01_3798),
		(
			"md4 31B",
			b"xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx",
			0x1ce7_d252,
			0x9820_01c5,
		),
		(
			"md4 32B",
			b"yyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyy",
			0x3f57_aeb0,
			0xf12a_72d5,
		),
		(
			"md4 33B",
			b"zzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzz",
			0xa2bb_5036,
			0x8da9_8cff,
		),
		(
			"md4 64B",
			b"vvvvvvvvvvvvvvvvvvvvvvvvvvvvvvvvvvvvvvvvvvvvvvvvvvvvvvvvvvvvvvvv",
			0x4a2d_7562,
			0x6d88_2147,
		),
		(
			"md4 65B",
			b"uuuuuuuuuuuuuuuuuuuuuuuuuuuuuuuuuuuuuuuuuuuuuuuuuuuuuuuuuuuuuuuuu",
			0x54d3_f17c,
			0x3f53_f6df,
		),
		("md4 hi 0x80", b"\x80", 0xc0a1_1d44, 0x2043_1a02),
		("md4 hi ff41", b"\xffA", 0xe407_1388, 0x2f3c_e75a),
		("md4 hi c3a9", b"\xc3\xa9", 0x3871_af94, 0xb29f_0183),
		("md4 u 0x80", b"\x80", 0xa313_98b6, 0xd530_dc4a),
		("md4 u ff41", b"\xffA", 0x324c_a92e, 0x54be_7179),
		("md4 u c3a9", b"\xc3\xa9", 0x75ac_6122, 0x28a5_ce47),
		("tea hello", b"hello", 0x887b_f076, 0x57b5_6fa5),
		("tea 0x80", b"\x80", 0xc773_1d16, 0x63b8_9735),
		("tea u 0x80", b"\x80", 0xc6a9_066c, 0x202d_e1f1),
		("legacy hello", b"hello", 0x3225_2546, 0x0000_0000),
		("legacy 0x80", b"\x80", 0x26f2_c94c, 0x0000_0000),
		("legacy u 0x80", b"\x80", 0xb7bc_db4c, 0x0000_0000),
	];

	#[test]
	fn hash_gt_half_md4_signed() {
		for &(name, want_h, want_m) in GT_HASHES {
			let (h, m) = dir_hash(name.as_bytes(), DX_HASH_HALF_MD4, GT_SEED)
				.unwrap_or_else(|| panic!("no hash for {name}"));
			assert_eq!(h, want_h, "hash mismatch for {name}");
			assert_eq!(m, want_m, "minor mismatch for {name}");
		}
	}

	#[test]
	fn hash_edge_cases() {
		/* (label, bytes, expected) dispatched by label prefix. */
		for &(label, name, want_h, want_m) in EDGE_HASHES {
			let hv = if label.starts_with("md4 u") {
				DX_HASH_HALF_MD4_UNSIGNED
			} else if label.starts_with("md4") {
				DX_HASH_HALF_MD4
			} else if label.starts_with("tea u") {
				DX_HASH_TEA_UNSIGNED
			} else if label.starts_with("tea") {
				DX_HASH_TEA
			} else if label.starts_with("legacy u") {
				DX_HASH_LEGACY_UNSIGNED
			} else {
				DX_HASH_LEGACY
			};
			let (h, m) =
				dir_hash(name, hv, GT_SEED).unwrap_or_else(|| panic!("no hash for {label}"));
			assert_eq!(h, want_h, "hash mismatch for {label}");
			assert_eq!(m, want_m, "minor mismatch for {label}");
		}
	}

	#[test]
	fn hash_siphash_unsupported() {
		assert!(dir_hash(b"anything", DX_HASH_SIPHASH, GT_SEED).is_none());
	} /* Real dx_root block 4417 from the ground-truth image (/indexed,
	 * inode 13). First 72 bytes: fake dot, fake dotdot, info, countlimit,
	 * header slot, 3 entries. Layout per Linux fs/ext4/namei.h. */
	const DX_ROOT_BLK4417: &[u8] = &[
		/* fake dot: ino=13, rec=12, nlen=1, ft=DIR, "." */
		0x0d, 0x00, 0x00, 0x00, 0x0c, 0x00, 0x01, 0x02, 0x2e, 0x00, 0x00, 0x00,
		/* fake dotdot: ino=2, rec=1012, nlen=2, ft=DIR, ".." */
		0x02, 0x00, 0x00, 0x00, 0xf4, 0x03, 0x02, 0x02, 0x2e, 0x2e, 0x00, 0x00,
		/* info @24: reserved_zero=0, hv=1, info_len=8, indirect=0, flags=0 */
		0x00, 0x00, 0x00, 0x00, 0x01, 0x08, 0x00, 0x00,
		/* countlimit @32: limit=123, count=4 */
		0x7b, 0x00, 0x04, 0x00, /* header slot block @36 = 1 (lowest range -> leaf 1) */
		0x01, 0x00, 0x00, 0x00, /* entry[1] @40: hash=0x335d7b46, block=3 */
		0x46, 0x7b, 0x5d, 0x33, 0x03, 0x00, 0x00, 0x00,
		/* entry[2] @48: hash=0x79fad566, block=2 */
		0x66, 0xd5, 0xfa, 0x79, 0x02, 0x00, 0x00, 0x00,
		/* entry[3] @56: hash=0xbc7def12, block=4 */
		0x12, 0xef, 0x7d, 0xbc, 0x04, 0x00, 0x00, 0x00,
	];

	#[test]
	fn parse_dx_root_real_block() {
		let root = parse_dx_root(DX_ROOT_BLK4417).expect("real dx_root must parse");
		assert_eq!(root.hash_version, DX_HASH_HALF_MD4);
		assert_eq!(root.info_length, 8);
		assert_eq!(root.indirect_levels, 0);
		assert_eq!(root.unused_flags, 0);
		assert_eq!(root.limit, 123);
		assert_eq!(root.count, 4);
		assert_eq!(root.entries_off, 32);
	}

	#[test]
	fn parse_dx_root_rejects_linear_block() {
		/* A linear dir block: "." entry then ".." then zeros. The old
		 * scanner mistook the fake dx dirents for linear entries; the
		 * parser must NOT accept a block whose info region is garbage. */
		let mut blk = [0u8; 1024];
		/* real "." entry: ino=13 rec=12 nlen=1 ft=2 */
		blk[0..4].copy_from_slice(&13u32.to_le_bytes());
		blk[4..6].copy_from_slice(&12u16.to_le_bytes());
		blk[6] = 1;
		blk[7] = 2;
		blk[8] = b'.';
		/* ".." entry: ino=2 rec=1012 nlen=2 ft=2 */
		blk[12..16].copy_from_slice(&2u32.to_le_bytes());
		blk[12 + 4..12 + 6].copy_from_slice(&1012u16.to_le_bytes());
		blk[12 + 6] = 2;
		blk[12 + 7] = 2;
		blk[12 + 8] = b'.';
		blk[12 + 9] = b'.';
		/* info region @24 all zero -> hash_version 0 = not indexed */
		assert!(parse_dx_root(&blk).is_none());
	}

	#[test]
	fn dx_slot_header_and_entries() {
		/* Slot 0 (header): implicit hash 0, block from its block field. */
		let (h, b) = dx_slot(DX_ROOT_BLK4417, 32, 0).expect("slot 0");
		assert_eq!(h, 0);
		assert_eq!(b, 1);
		let (h, b) = dx_slot(DX_ROOT_BLK4417, 32, 1).expect("slot 1");
		assert_eq!(h, 0x335d_7b46);
		assert_eq!(b, 3);
		let (h, b) = dx_slot(DX_ROOT_BLK4417, 32, 3).expect("slot 3");
		assert_eq!(h, 0xbc7d_ef12);
		assert_eq!(b, 4);
		assert!(dx_slot(DX_ROOT_BLK4417, 32, 4).is_none());
	}

	#[test]
	fn dx_probe_slot_selection() {
		/* Linux dx_probe: last slot with hash <= target; header slot when
		 * target is below the first real entry hash. */
		assert_eq!(dx_probe_slot(DX_ROOT_BLK4417, 32, 4, 0x0000_0001), Some(0));
		assert_eq!(dx_probe_slot(DX_ROOT_BLK4417, 32, 4, 0x335d_7b45), Some(0));
		/* boundary hash belongs to the slot that carries it */
		assert_eq!(dx_probe_slot(DX_ROOT_BLK4417, 32, 4, 0x335d_7b46), Some(1));
		assert_eq!(dx_probe_slot(DX_ROOT_BLK4417, 32, 4, 0x79fa_d565), Some(1));
		assert_eq!(dx_probe_slot(DX_ROOT_BLK4417, 32, 4, 0x79fa_d566), Some(2));
		assert_eq!(dx_probe_slot(DX_ROOT_BLK4417, 32, 4, 0xbc7d_ef12), Some(3));
		assert_eq!(dx_probe_slot(DX_ROOT_BLK4417, 32, 4, 0xffff_ffff), Some(3));
		/* count=0 is invalid (Linux fails the lookup) */
		assert_eq!(dx_probe_slot(DX_ROOT_BLK4417, 32, 0, 0x123), None);
	}

	#[test]
	fn dx_block_masked() {
		/* dx_get_block masks the top 4 bits (coalesce-on-delete future). */
		let mut blk = DX_ROOT_BLK4417.to_vec();
		/* header slot block field @36..40 <- 0xF0000001 */
		blk[36..40].copy_from_slice(&0xF000_0001u32.to_le_bytes());
		let (_, b) = dx_slot(&blk, 32, 0).unwrap();
		assert_eq!(b, 1);
	} /* Synthetic leaf block: two real entries + zero padding + dirent tail.
	 * Leaf layout is plain ext4 dirents (ino, rec_len, nlen, ft, name). */
	fn make_leaf_block() -> alloc::vec::Vec<u8> {
		let mut b = alloc::vec![0u8; 1024];
		/* entry 1 @0: ino=21, rec=44, nlen=20, ft=REG */
		b[0..4].copy_from_slice(&21u32.to_le_bytes());
		b[4..6].copy_from_slice(&44u16.to_le_bytes());
		b[6] = 20;
		b[7] = 1;
		b[8..28].copy_from_slice(b"leaf_file_one.datXXX");
		/* entry 2 @44: ino=22, rec extends to tail start (1024-44-12) */
		b[44..48].copy_from_slice(&22u32.to_le_bytes());
		b[48..50].copy_from_slice(&((1024 - 44 - 12) as u16).to_le_bytes());
		b[50] = 20;
		b[51] = 1;
		b[52..72].copy_from_slice(b"leaf_file_two.datXXX");
		/* dirent tail @1012: ino=0, rec=12, nlen=0, ft=0xDE, csum */
		b[1012..1016].copy_from_slice(&0u32.to_le_bytes());
		b[1016..1018].copy_from_slice(&12u16.to_le_bytes());
		b[1018] = 0;
		b[1019] = 0xde;
		b[1020..1024].copy_from_slice(&0x4257_3e69u32.to_le_bytes());
		b
	}

	#[test]
	fn leaf_scan_finds_entries_skips_tail() {
		let blk = make_leaf_block();
		let mut found = alloc::vec::Vec::new();
		scan_leaf_dirents(&blk, |ino, ft, name| {
			found.push((
				ino,
				ft,
				alloc::string::String::from_utf8_lossy(name).into_owned(),
			));
			true
		});
		assert_eq!(found.len(), 2, "tail and empty slots must be skipped");
		assert_eq!(found[0].0, 21);
		assert_eq!(found[1].0, 22);
		/* file_type byte must be plumbed through (byte 7 of each dirent) */
		assert_eq!(found[0].1, 1);
		assert_eq!(found[1].1, 1);
		assert!(found[0].2.starts_with("leaf_file_one"));
		assert!(found[1].2.starts_with("leaf_file_two"));
	}

	#[test]
	fn leaf_scan_stop_early() {
		let blk = make_leaf_block();
		let mut count = 0;
		scan_leaf_dirents(&blk, |_ino, _ft, _name| {
			count += 1;
			false /* stop after first */
		});
		assert_eq!(count, 1);
	}

	#[test]
	fn dx_node_parse_synthetic() {
		/* dx_node: fake dirent (8B) + countlimit + entries. */
		let mut blk = [0u8; 1024];
		/* fake dirent: ino=0, rec=8, nlen=0, ft=0 */
		blk[0..4].copy_from_slice(&0u32.to_le_bytes());
		blk[4..6].copy_from_slice(&8u16.to_le_bytes());
		/* countlimit @8: limit=126, count=3 (header + 2 real entries) */
		blk[8..10].copy_from_slice(&126u16.to_le_bytes());
		blk[10..12].copy_from_slice(&3u16.to_le_bytes());
		/* entry[1] @16: hash=0x11111111, block=10 */
		blk[16..20].copy_from_slice(&0x1111_1111u32.to_le_bytes());
		blk[20..24].copy_from_slice(&10u32.to_le_bytes());
		/* entry[2] @24: hash=0x22222222, block=11 */
		blk[24..28].copy_from_slice(&0x2222_2222u32.to_le_bytes());
		blk[28..32].copy_from_slice(&11u32.to_le_bytes());
		let node = parse_dx_node(&blk).expect("dx_node must parse");
		assert_eq!(node.limit, 126);
		assert_eq!(node.count, 3);
		assert_eq!(node.entries_off, 8);
		assert_eq!(dx_probe_slot(&blk, 8, 3, 0x1111_1111), Some(1));
		assert_eq!(dx_probe_slot(&blk, 8, 3, 0x2222_2222), Some(2));
		assert_eq!(dx_probe_slot(&blk, 8, 3, 0x0000_0000), Some(0));
	}
}
