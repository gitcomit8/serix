/*
 * ext2/mod.rs - ext2 Filesystem Driver Registration
 *
 * Implements FsDriver for ext2. Call fs::ext2::init() at boot to
 * register the driver with the global filesystem registry.
 */

extern crate alloc;
use crate::{BlockDev, FsDriver};
use alloc::sync::Arc;
use spin::Mutex;
use vfs::INode;

pub mod bgdt;
pub mod bitmap_alloc;
pub mod dir;
pub mod inode;
pub mod inode_impl;
pub mod superblock;

use bgdt::BgDescTable;
use inode_impl::{Ext2DirINode, Ext2State};
use superblock::Superblock;

/* ------------------------------------------------------------------ */
/*  Ext2Driver                                                         */
/* ------------------------------------------------------------------ */

pub struct Ext2Driver;

impl FsDriver for Ext2Driver {
	fn name(&self) -> &'static str {
		"ext2"
	}

	/*
	 * probe - Check magic at byte 1024 (sector 2, offset 56 within sector).
	 *
	 * Superblock spans sectors 2-3. The magic field is at byte offset 56
	 * from the start of the superblock (i.e. byte 56 within sector 2).
	 *
	 * Volumes carrying the EXTENTS incompatible feature are ext4, not ext2:
	 * the ext2 driver has no extent support, so claiming them would hand
	 * back a root that misparses every directory. The ext4 driver (which
	 * requires extents) gets its chance instead.
	 */
	fn probe(&self, dev: &dyn BlockDev) -> bool {
		let mut buf = [0u8; 512];
		if !dev.read_block(2, &mut buf) {
			return false;
		}
		if u16::from_le_bytes([buf[56], buf[57]]) != superblock::EXT2_MAGIC {
			return false;
		}
		/* feature_incompat lives at superblock offset 0x60 (byte 96), which
		 * is still inside sector 2 (the superblock starts at byte 1024). */
		let feature_incompat = u32::from_le_bytes(buf[96..100].try_into().unwrap());
		feature_incompat & superblock::INCOMPAT_EXTENTS == 0
	}

	/*
	 * mount - Parse superblock + BGDT, return root directory INode (inode 2).
	 */
	fn mount(&self, dev: Arc<dyn BlockDev>) -> Option<Arc<dyn INode>> {
		let dev = Arc::new(crate::CachedBlockDev::new(dev)) as Arc<dyn BlockDev>;
		let sb = Superblock::read(dev.as_ref())?;
		let bgdt = BgDescTable::read(dev.as_ref(), &sb);
		let state = Arc::new(Mutex::new(Ext2State { dev, sb, bgdt }));
		Some(Arc::new(Ext2DirINode { ino: 2, state }))
	}
}

/* ------------------------------------------------------------------ */
/*  Public init                                                        */
/* ------------------------------------------------------------------ */

/*
 * init - Register the ext2 driver with the global filesystem registry.
 *
 * Call once at boot before any mount operations.
 */
pub fn init() {
	crate::register(Arc::new(Ext2Driver));
}
