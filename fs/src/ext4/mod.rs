/*
 * ext4/mod.rs - ext4 filesystem driver (Ring-3 daemon backed)
 */

pub mod bgdt;
pub mod bitmap_alloc;
pub mod dir;
pub mod extent;
pub mod format;
pub mod htree;
pub mod inode;
pub mod ipc;
pub mod journal;
#[cfg(feature = "kernel")]
pub mod kernel_stub;
pub mod superblock;

pub use superblock::Superblock;

#[cfg(feature = "kernel")]
extern crate alloc;
#[cfg(feature = "kernel")]
use crate::{BlockDev, FsDriver};
#[cfg(feature = "kernel")]
use alloc::sync::Arc;
#[cfg(feature = "kernel")]
use vfs::INode;

#[cfg(feature = "kernel")]
pub fn init() {
	crate::register(Arc::new(Ext4Driver));
}

#[cfg(feature = "kernel")]
pub struct Ext4Driver;

#[cfg(feature = "kernel")]
impl FsDriver for Ext4Driver {
	fn name(&self) -> &'static str {
		"ext4"
	}

	fn probe(&self, dev: &dyn BlockDev) -> bool {
		let sb = match Superblock::read(dev) {
			Some(s) => s,
			None => return false,
		};
		/* Must have extents; must NOT have 64-bit (we don't support it yet) */
		use superblock::{INCOMPAT_64BIT, INCOMPAT_EXTENTS};
		sb.feature_incompat & INCOMPAT_EXTENTS != 0 && sb.feature_incompat & INCOMPAT_64BIT == 0
	}

	fn mount(&self, dev: Arc<dyn BlockDev>) -> Option<Arc<dyn INode>> {
		let devices = DEVICES.lock();
		let slot = devices.iter().position(|bound| {
			bound.as_ref().is_some_and(|b| Arc::ptr_eq(&dev, b))
		})?;
		let volume = if slot == 0 { 0 } else { ipc::DATA_VOLUME };
		Some(Arc::new(kernel_stub::Ext4DirStub { ino: 2, volume }))
	}
}

/* Track the exact devices delegated to ext4d. Never alias an unbound disk. */
#[cfg(feature = "kernel")]
pub static DEVICES: spin::Mutex<[Option<Arc<dyn BlockDev>>; 2]> =
	spin::Mutex::new([None, None]);
