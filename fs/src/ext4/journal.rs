/*
 * Internal JBD2 recovery. See Linux fs/jbd2/recovery.c and include/linux/jbd2.h.
 * Use a bounded plan of log offsets, never a collection of block images.
 */
use super::{bgdt::BgDescTable, inode::Inode, superblock::*};
use crate::BlockDev;
use alloc::vec;

const MAGIC: u32 = 0xc03b3998;
/* At most 6 KiB of log references in ext4d's 64 KiB bump heap. */
const MAX_RECORDS: usize = 512;
const REVOKE: u32 = 1;
const WIDE: u32 = 2;
const V2: u32 = 8;
const V3: u32 = 16;
const ESCAPE: u32 = 1;
const SAME_UUID: u32 = 2;
const LAST: u32 = 8;

fn be(buf: &[u8], off: usize) -> u32 {
	u32::from_be_bytes(buf[off..off + 4].try_into().unwrap())
}

fn le(buf: &[u8], off: usize) -> u32 {
	u32::from_le_bytes(buf[off..off + 4].try_into().unwrap())
}

fn crc(mut sum: u32, bytes: &[u8]) -> u32 {
	for &byte in bytes {
		sum ^= byte as u32;
		for _ in 0..8 {
			sum = (sum >> 1) ^ (0x82f63b78 & 0u32.wrapping_sub(sum & 1));
		}
	}
	sum
}

fn checksum(buf: &mut [u8], pos: usize, seed: u32) -> bool {
	let stored = be(buf, pos);
	buf[pos..pos + 4].fill(0);
	let valid = crc(seed, buf) == stored;
	buf[pos..pos + 4].copy_from_slice(&stored.to_be_bytes());
	valid
}

fn require(ok: bool) -> Option<()> {
	ok.then_some(())
}

struct Log<'a> {
	dev: &'a dyn BlockDev,
	sb: &'a Superblock,
	ranges: [core::ops::Range<u32>; 4],
	len: u32,
	first: u32,
	features: u32,
	seed: u32,
	uuid: &'a [u8],
}

struct Record {
	home: u32,
	source: u32, /* zero denotes a revoke */
	escaped: bool,
}

impl Log<'_> {
	fn physical(&self, mut index: u32) -> Option<u32> {
		for range in &self.ranges {
			let size = range.end - range.start;
			if index < size {
				return Some(range.start + index);
			}
			index -= size;
		}
		None
	}

	fn read(&self, block: u32, buf: &mut [u8]) -> Option<()> {
		require(block < self.len)?;
		let sector = self.sb.block_to_sector(self.physical(block)? as u64);
		for (i, chunk) in buf.chunks_exact_mut(512).enumerate() {
			require(self
				.dev
				.read_block(sector + i as u64, chunk.try_into().ok()?))?;
		}
		Some(())
	}

	fn next(&self, block: u32) -> u32 {
		if block + 1 == self.len {
			self.first
		} else {
			block + 1
		}
	}

	fn target(&self, home: u32) -> Option<()> {
		require(home > self.sb.first_data_block
			&& home < self.sb.blocks_count_lo
			&& !self.ranges.iter().any(|r| r.contains(&home)))
	}

	/* Scan through the last complete commit before issuing any home writes. */
	fn replay(&self, mut pos: u32, mut seq: u32) -> Option<u32> {
		let mut control = vec![0; self.sb.block_size()];
		let mut data = vec![0; control.len()];
		let mut records = alloc::vec::Vec::new();
		records.try_reserve_exact(MAX_RECORDS).ok()?;
		let mut committed = 0;
		let mut remaining = self.len - self.first;
		let checksummed = self.features & (V2 | V3) != 0;
		let wide = self.features & WIDE != 0;
		let v3 = self.features & V3 != 0;
		let end = control.len() - if checksummed { 4 } else { 0 };
		let mut bad_data = false;
		let mut seen_header = false;
		loop {
			require(remaining > 0)?;
			remaining -= 1;
			self.read(pos, &mut control)?;
			pos = self.next(pos);
			if be(&control, 0) != MAGIC || be(&control, 8) != seq {
				/* Stale blocks terminate the scan. A bad starting header is ambiguous. */
				require(seen_header)?;
				break;
			}
			seen_header = true;
			let kind = be(&control, 4);
			if checksummed {
				let field = if kind == 2 { 16 } else { end };
				require(checksum(&mut control, field, self.seed))?;
			}
			match kind {
				1 => {
					let mut off = 12;
					loop {
						/* Linux journal_tag_bytes adds two bytes for v2. */
						let width = if v3 {
							16
						} else {
							8 + 4 * usize::from(wide)
								+ 2 * usize::from(checksummed)
						};
						require(off + width <= end
							&& remaining > 0
							&& records.len() < MAX_RECORDS)?;
						let home = be(&control, off);
						self.target(home)?;
						let flags = be(&control, off + 4);
						let flags = if v3 { flags } else { flags & 0xffff };
						require(flags & !(ESCAPE | SAME_UUID | LAST) == 0)?;
						if wide || v3 {
							require(be(&control, off + 8) == 0)?;
						}
						let expected = if v3 {
							be(&control, off + 12)
						} else {
							be(&control, off + 4) >> 16
						};
						off += width;
						if flags & SAME_UUID == 0 {
							/* debugfs writes a zero UUID for internal journal tags. */
							require(off + 16 <= end
								&& (&control[off..off + 16]
									== self.uuid
									|| control
										[off..off + 16]
										== [0; 16]))?;
							off += 16;
						}
						self.read(pos, &mut data)?;
						if checksummed {
							let sum = crc(
								crc(self.seed, &seq.to_be_bytes()),
								&data,
							);
							bad_data |= expected
								!= if v3 {
									sum
								} else {
									sum & 0xffff
								};
						}
						records.push(Record {
							home,
							source: pos,
							escaped: flags & ESCAPE != 0,
						});
						pos = self.next(pos);
						remaining -= 1;
						if flags & LAST != 0 {
							break;
						}
					}
				}
				5 => {
					require(self.features & REVOKE != 0)?;
					let count = be(&control, 12) as usize;
					let step = if wide { 8 } else { 4 };
					require(count >= 16
						&& count <= end
						&& (count - 16) % step == 0)?;
					for off in (16..count).step_by(step) {
						require(records.len() < MAX_RECORDS
							&& (!wide || be(&control, off) == 0))?;
						let home = be(&control, off + step - 4);
						self.target(home)?;
						records.push(Record {
							home,
							source: 0,
							escaped: false,
						});
					}
				}
				2 => {
					require(!bad_data)?;
					committed = records.len();
					seq = seq.wrapping_add(1);
				}
				_ => return None,
			}
		}

		let valid = &records[..committed];
		for (i, record) in valid.iter().enumerate() {
			if record.source == 0
				|| valid[i + 1..].iter().any(|r| r.home == record.home)
			{
				continue;
			}
			self.read(record.source, &mut data)?;
			if record.escaped {
				data[..4].copy_from_slice(&MAGIC.to_be_bytes());
			}
			let sector = self.sb.block_to_sector(record.home as u64);
			for (i, chunk) in data.chunks_exact(512).enumerate() {
				require(self
					.dev
					.write_block(sector + i as u64, chunk.try_into().ok()?))?;
			}
		}
		Some(seq)
	}
}

/* Accept only internal journals with initialized inline extents. */
pub fn recover(dev: &dyn BlockDev, mut sb: Superblock) -> Option<()> {
	let dirty = sb.feature_incompat & INCOMPAT_RECOVER != 0;
	require(sb.journal_inum == 8 && sb.feature_compat & COMPAT_HAS_JOURNAL != 0)?;
	sb.journal_inum = 0;
	sb.feature_compat &= !COMPAT_HAS_JOURNAL;
	sb.feature_incompat &= !INCOMPAT_RECOVER;
	require(sb.supports_live_mount() && sb.num_block_groups() <= 64)?;
	require(sb.inodes_count >= 8 && sb.inodes_per_group >= 8)?;
	require(sb.first_data_block == u32::from(sb.log_block_size == 0))?;
	require(sb.block_to_sector(sb.blocks_count_lo as u64) <= dev.sector_count())?;
	let mut raw = [0; 512];
	let mut probe = [0; 512];
	require(dev.read_block(
		sb.block_to_sector(sb.blocks_count_lo as u64) - 1,
		&mut probe,
	))?;
	require(dev.read_block(2, &mut raw))?;
	/* Exclude metadata_csum, bigalloc, orphan processing and external journals. */
	require(le(&raw, 100) & !0x7f == 0 && le(&raw, 232) == 0 && le(&raw, 228) == 0)?;
	require(raw[208..224] == [0; 16] && le(&raw, 92) & 0x400 == 0)?;
	require(le(&raw, 92) & !(0x4 | 0x8 | 0x10 | 0x20 | 0x200 | 0x1000) == 0)?;
	require(le(&raw, 56) >> 16 == 1 && sb.desc_size == 32)?;
	let uuid = &raw[104..120];
	let groups = BgDescTable::read_checked(dev, &sb)?;
	let table_len = (sb.inodes_per_group as u64 * sb.inode_size as u64)
		.div_ceil(sb.block_size() as u64);
	let inode = Inode::read(dev, &sb, &groups, 8)?;
	require(inode.uses_extents() && inode.mode & 0xf000 == 0x8000)?;
	let root = inode.block;
	let count = (root[0] >> 16) as usize;
	require(root[0] as u16 == 0xf30a && (1..=4).contains(&count) && root[1] == 4)?;
	let mut ranges = core::array::from_fn(|_| 0..0);
	let mut len = 0u32;
	for (i, ex) in root[3..].chunks_exact(3).take(count).enumerate() {
		require(ex[0] == len && (1..=32768).contains(&ex[1]))?;
		let end = ex[2].checked_add(ex[1])?;
		require(ex[2] as u64 > sb.bgdt_block() && end <= sb.blocks_count_lo)?;
		require(ranges[..i].iter().all(|r| end <= r.start || ex[2] >= r.end))?;
		for group in &groups.entries {
			let interval = ex[2]..end;
			require(!interval.contains(&group.block_bitmap)
				&& !interval.contains(&group.inode_bitmap))?;
			require(end <= group.inode_table
				|| ex[2] as u64 >= group.inode_table as u64 + table_len)?;
		}
		ranges[i] = ex[2]..end;
		len += ex[1];
	}
	let base = ranges[0].start;
	require(len >= 1024 && inode.size == len * sb.block_size() as u32)?;
	require(inode.blocks as u64 == sb.block_to_sector(len as u64))?;
	let mut js = [0; 1024];
	let sector = sb.block_to_sector(base as u64);
	for (i, chunk) in js.chunks_exact_mut(512).enumerate() {
		require(dev.read_block(sector + i as u64, chunk.try_into().ok()?))?;
	}
	require(be(&js, 0) == MAGIC && be(&js, 4) == 4 && be(&js, 12) == sb.block_size() as u32)?;
	require(be(&js, 16) == len && &js[48..64] == uuid && be(&js, 64) == 1)?;
	require(be(&js, 32) == 0 && be(&js, 36) == 0 && be(&js, 44) == 0)?;
	let features = be(&js, 40);
	require(features & !(REVOKE | WIDE | V2 | V3) == 0 && features & (V2 | V3) != V2 | V3)?;
	let csum = features & (V2 | V3) != 0;
	if csum {
		require(js[80] == 4 && checksum(&mut js, 252, !0))?;
	}
	/* JBD2 clears the log only after all committed home writes succeeded. */
	let first = be(&js, 20);
	let start = be(&js, 28);
	require(first == 1 && first < len)?;
	if !dirty {
		return require(start == 0);
	}
	if start != 0 {
		require((first..len).contains(&start))?;
		let log = Log {
			dev,
			sb: &sb,
			ranges,
			len,
			first,
			features,
			seed: crc(!0, uuid),
			uuid,
		};
		let seq = log.replay(start, be(&js, 24))?;
		js[24..28].copy_from_slice(&seq.to_be_bytes());
		js[28..32].fill(0);
		if csum {
			js[252..256].fill(0);
			let sum = crc(!0, &js);
			js[252..256].copy_from_slice(&sum.to_be_bytes());
		}
		require(dev.write_block(sector, (&js[..512]).try_into().ok()?))?;
	}
	/* Drivers complete writes synchronously, with write-through or NVMe flush. */
	let mut updated = [0; 512];
	require(dev.read_block(2, &mut updated))?;
	require(updated[24..40] == raw[24..40] && updated[92..120] == raw[92..120])?;
	require(updated[224..236] == raw[224..236] && updated[4..8] == raw[4..8])?;
	updated[96..100].copy_from_slice(&sb.feature_incompat.to_le_bytes());
	require(dev.write_block(2, &updated))
}
