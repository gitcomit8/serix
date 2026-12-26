/*
 * ext4/superblock.rs - ext4 Superblock Parser
 *
 * Reads the 1024-byte superblock from sector 2 (byte offset 1024).
 * Identical magic to ext2/ext3 (0xEF53); distinguished by feature flags.
 */

use crate::BlockDev;

pub const EXT4_MAGIC: u16 = 0xEF53;
/* Compatible features */
pub const COMPAT_HAS_JOURNAL: u32 = 0x0004;
/* Incompatible features we must understand to mount read-write */
pub const INCOMPAT_FILETYPE: u32 = 0x0002;
pub const INCOMPAT_RECOVER: u32 = 0x0004;
pub const INCOMPAT_META_BG: u32 = 0x0010;
pub const INCOMPAT_EXTENTS: u32 = 0x0040;
pub const INCOMPAT_64BIT: u32 = 0x0080; /* we reject this */
pub const INCOMPAT_FLEX_BG: u32 = 0x0200; /* harmless for our use */
const SUPPORTED_INCOMPAT: u32 = INCOMPAT_EXTENTS | INCOMPAT_FLEX_BG | INCOMPAT_FILETYPE;

pub struct Superblock {
	pub inodes_count: u32,
	pub blocks_count_lo: u32,
	pub free_blocks_lo: u32,
	pub free_inodes: u32,
	pub first_data_block: u32,
	pub log_block_size: u32,
	pub blocks_per_group: u32,
	pub inodes_per_group: u32,
	pub magic: u16,
	pub inode_size: u16,
	pub first_ino: u32,
	pub feature_incompat: u32,
	pub feature_compat: u32,
	/*
	 * s_journal_inum (superblock offset 0xE0): inode number of the journal
	 * inode, or 0 on a journal-less filesystem. This is the authoritative
	 * "has journal" signal — mke2fs only sets it when -O has_journal is in
	 * effect. Callers must not assume a journal exists from geometry alone:
	 * the block right after the inode table is ordinary data on a
	 * journal-less volume, and writing a journal there corrupts it.
	 */
	pub journal_inum: u32,
	pub desc_size: u16, /* size of each BGDT entry (32 or 64 bytes) */
	/*
	 * s_hash_seed (superblock offset 0xEC) and s_flags (0x160) drive the
	 * HTree directory hash: a nonzero seed replaces the MD4/Tea IV, and
	 * EXT2_FLAGS_UNSIGNED_HASH (0x2) shifts hv<=2 to its +3 variant.
	 * See fs/ext4/hash.c and fs/ext4/super.c.
	 */
	pub hash_seed: [u32; 4],
	pub hash_unsigned: bool,
}

impl Superblock {
	pub fn read(dev: &dyn BlockDev) -> Option<Self> {
		let mut s2 = [0u8; 512];
		let mut s3 = [0u8; 512];
		if !dev.read_block(2, &mut s2) {
			return None;
		}
		if !dev.read_block(3, &mut s3) {
			return None;
		}
		let mut raw = [0u8; 1024];
		raw[..512].copy_from_slice(&s2);
		raw[512..].copy_from_slice(&s3);

		let magic = u16::from_le_bytes([raw[56], raw[57]]);
		if magic != EXT4_MAGIC {
			return None;
		}

		let feature_incompat = u32::from_le_bytes(raw[96..100].try_into().ok()?);
		/* Reject 64-bit addressing — we only handle 32-bit block numbers */
		if feature_incompat & INCOMPAT_64BIT != 0 {
			return None;
		}

		let desc_size = u16::from_le_bytes([raw[254], raw[255]]);
		let desc_size = if desc_size < 32 { 32 } else { desc_size };
		if desc_size > 64 {
			return None;
		}

		Some(Superblock {
			inodes_count: u32::from_le_bytes(raw[0..4].try_into().ok()?),
			blocks_count_lo: u32::from_le_bytes(raw[4..8].try_into().ok()?),
			free_blocks_lo: u32::from_le_bytes(raw[12..16].try_into().ok()?),
			free_inodes: u32::from_le_bytes(raw[16..20].try_into().ok()?),
			first_data_block: u32::from_le_bytes(raw[20..24].try_into().ok()?),
			log_block_size: u32::from_le_bytes(raw[24..28].try_into().ok()?),
			blocks_per_group: u32::from_le_bytes(raw[32..36].try_into().ok()?),
			inodes_per_group: u32::from_le_bytes(raw[40..44].try_into().ok()?),
			magic,
			inode_size: u16::from_le_bytes(raw[88..90].try_into().ok()?),
			first_ino: u32::from_le_bytes(raw[84..88].try_into().ok()?),
			feature_incompat,
			feature_compat: u32::from_le_bytes(raw[92..96].try_into().ok()?),
			journal_inum: u32::from_le_bytes(raw[224..228].try_into().ok()?),
			desc_size,
			hash_seed: [
				u32::from_le_bytes(raw[236..240].try_into().ok()?),
				u32::from_le_bytes(raw[240..244].try_into().ok()?),
				u32::from_le_bytes(raw[244..248].try_into().ok()?),
				u32::from_le_bytes(raw[248..252].try_into().ok()?),
			],
			hash_unsigned: u32::from_le_bytes(raw[352..356].try_into().ok()?) & 0x2 != 0,
		})
	}

	/*
	 * supports_live_mount - Accept only the journal-free ext4 subset we implement.
	 *
	 * Incompatible features are mandatory: any bit outside our supported set
	 * (extents, flex_bg, filetype) must refuse the mount. A volume that needs
	 * journal recovery is also refused instead of mounting inconsistent metadata.
	 */
	pub fn supports_live_mount(&self) -> bool {
		let bsz = self.block_size();
		self.log_block_size <= 2
			&& (1024..=4096).contains(&bsz)
			&& self.feature_incompat & INCOMPAT_EXTENTS != 0
			&& self.feature_incompat & INCOMPAT_64BIT == 0
			&& self.feature_incompat & INCOMPAT_RECOVER == 0
			&& self.feature_incompat & !SUPPORTED_INCOMPAT == 0
			&& self.journal_inum == 0
			&& self.blocks_count_lo > self.first_data_block
			&& self.blocks_per_group != 0
			&& self.blocks_per_group <= bsz as u32 * 8
			&& self.inodes_per_group != 0
			&& self.inodes_count != 0
			&& self.first_ino != 0
			&& matches!(self.inode_size, 128 | 256)
			&& matches!(self.desc_size, 32 | 64)
			&& self.num_block_groups() <= 1024
	}

	pub fn block_size(&self) -> usize {
		1024 << self.log_block_size
	}
	pub fn sectors_per_block(&self) -> u64 {
		(self.block_size() / 512) as u64
	}
	pub fn block_to_sector(&self, b: u64) -> u64 {
		b * self.sectors_per_block()
	}

	pub fn num_block_groups(&self) -> usize {
		let n = (self.blocks_count_lo.saturating_sub(self.first_data_block) as usize
			+ self.blocks_per_group as usize
			- 1)
			/ self.blocks_per_group as usize;
		core::cmp::max(n, 1)
	}

	pub fn bgdt_block(&self) -> u64 {
		(self.first_data_block + 1) as u64
	}

	/* Calculate the journal block position (after inode table) */
	pub fn journal_block(&self) -> Option<u32> {
		/*
		 * A journal only exists when the superblock names a journal inode
		 * (s_journal_inum != 0, offset 0xE0). On a journal-less volume the
		 * block right after the inode table holds ordinary file data — the
		 * historical "compute a journal position" heuristic below would
		 * hand that data block back as a journal, and any transaction
		 * write would silently corrupt it. Return None instead so callers
		 * skip journaling entirely.
		 */
		if self.journal_inum == 0 {
			return None;
		}
		/*
		 * Heuristic journal position (ext4 reserves the block after the
		 * inode table when it creates an inline journal, and mke2fs places
		 * an external journal inode's data there by convention). Used only
		 * when a journal inode exists; the authoritative location would be
		 * the journal inode's extent tree.
		 */
		let inode_size = 256u32;
		let inode_table_blocks =
			((self.inodes_count as u32) * inode_size / self.block_size() as u32).max(1);
		/* BGDT is at first_data_block + 1, block bitmap at BGDT+1, inode bitmap at BGDT+2 */
		let bgdt = self.first_data_block + 1;
		let inode_table_block = bgdt + 3; /* BGDT + block_bitmap + inode_bitmap */
		Some(inode_table_block + inode_table_blocks)
	}

	pub fn inode_block_group(&self, ino: u32) -> u32 {
		(ino - 1) / self.inodes_per_group
	}
	pub fn inode_local_index(&self, ino: u32) -> u32 {
		(ino - 1) % self.inodes_per_group
	}

	pub fn write_free_counts(&self, dev: &dyn BlockDev) {
		let mut s2 = [0u8; 512];
		let mut s3 = [0u8; 512];
		if !dev.read_block(2, &mut s2) {
			return;
		}
		if !dev.read_block(3, &mut s3) {
			return;
		}
		let mut raw = [0u8; 1024];
		raw[..512].copy_from_slice(&s2);
		raw[512..].copy_from_slice(&s3);
		raw[12..16].copy_from_slice(&self.free_blocks_lo.to_le_bytes());
		raw[16..20].copy_from_slice(&self.free_inodes.to_le_bytes());
		s2.copy_from_slice(&raw[..512]);
		s3.copy_from_slice(&raw[512..]);
		dev.write_block(2, &s2);
		dev.write_block(3, &s3);
	}
}
