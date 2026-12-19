/*
 * dma.rs - Owned physically contiguous DMA memory
 *
 * Device rings and buffers must be physically contiguous and must not be
 * backed by ordinary stack or heap memory. DmaRegion owns such a run from
 * allocation until drop and releases it back to the frame allocator.
 */

use core::ptr::write_bytes;
use x86_64::structures::paging::PhysFrame;
use x86_64::PhysAddr;

use crate::{PAGE_ALLOC, hhdm_offset};

/*
 * struct DmaRegion - Owned physically contiguous, page-aligned memory
 */
pub struct DmaRegion {
	phys: PhysFrame,
	pages: usize,
}

impl DmaRegion {
	/*
	 * alloc - Allocate zeroed physically contiguous pages
	 * @pages: Number of 4 KiB pages; must be non-zero
	 */
	pub fn alloc(pages: usize) -> Option<Self> {
		if pages == 0 {
			return None;
		}
		let frame = PAGE_ALLOC.get()?.lock().frame_alloc.alloc_contiguous(pages)?;
		let mut region = Self { phys: frame, pages };
		unsafe {
			write_bytes(region.as_mut_ptr(), 0, pages * 4096);
		}
		Some(region)
	}

	/* alloc_zeroed - Allocate one or more zeroed DMA pages. */
	pub fn alloc_zeroed(pages: usize) -> Option<Self> {
		Self::alloc(pages)
	}

	pub fn phys(&self) -> PhysAddr {
		self.phys.start_address()
	}

	pub fn pages(&self) -> usize {
		self.pages
	}

	pub fn len(&self) -> usize {
		self.pages * 4096
	}

	pub fn as_ptr(&self) -> *const u8 {
		(hhdm_offset() + self.phys.start_address().as_u64()).as_ptr()
	}

	pub fn as_mut_ptr(&mut self) -> *mut u8 {
		(hhdm_offset() + self.phys.start_address().as_u64()).as_mut_ptr()
	}

	/* zero - Clear the entire owned region. */
	pub fn zero(&mut self) {
		unsafe { write_bytes(self.as_mut_ptr(), 0, self.len()) }
	}
}

impl Drop for DmaRegion {
	fn drop(&mut self) {
		if let Some(guard) = PAGE_ALLOC.get() {
			unsafe {
				guard.lock().frame_alloc.release_contiguous(self.phys, self.pages);
			}
		}
	}
}
