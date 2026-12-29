/*
 * Kernel Heap Allocator
 *
 * Provides dynamic memory allocation for the kernel using a linked list allocator.
 * Maps a contiguous virtual address range to physical frames for the heap.
 */

use linked_list_allocator::LockedHeap;
use x86_64::{PhysAddr, VirtAddr};
use x86_64::structures::paging::{
	FrameAllocator, Mapper, OffsetPageTable, Page, PageTableFlags, PhysFrame, Size4KiB,
};

/* Kernel heap virtual address range (must be in higher half for user page table compatibility) */
const HEAP_START: usize = 0xFFFF_C000_0000_0000;
const HEAP_SIZE: usize = 1024 * 1024; /* 1 MiB heap */

/* Maximum number of boot frames to pre-allocate */
pub const MAX_BOOT_FRAMES: usize = 65536;

/* Static array of pre-allocated physical frames */
pub static mut BOOT_FRAMES: [Option<PhysFrame>; MAX_BOOT_FRAMES] = [None; MAX_BOOT_FRAMES];

/* Global heap allocator instance */
#[global_allocator]
pub static HEAP_ALLOCATOR: LockedHeap = LockedHeap::empty();

/*
 * init_heap - Initialize the kernel heap
 * @mapper: Page table mapper
 * @frame_allocator: Physical frame allocator
 *
 * Maps virtual pages for the heap to physical frames and initializes the allocator.
 */
pub fn init_heap(
	mapper: &mut OffsetPageTable,
	frame_allocator: &mut impl FrameAllocator<Size4KiB>,
) {
	let page_range = {
		let heap_start = VirtAddr::new(HEAP_START as u64);
		let heap_end = VirtAddr::new((HEAP_START + HEAP_SIZE - 1) as u64);
		let start_page = Page::containing_address(heap_start);
		let end_page = Page::containing_address(heap_end);
		Page::range_inclusive(start_page, end_page)
	};

	/* Map each page in the heap range */
	for page in page_range {
		let frame = frame_allocator
			.allocate_frame()
			.expect("No frames available");
		let flags = PageTableFlags::PRESENT | PageTableFlags::WRITABLE;
		unsafe {
			mapper
				.map_to(page, frame, flags, frame_allocator)
				.expect("Mapping failed")
				.flush();
		}
	}

	/* Initialize the heap allocator */
	unsafe {
		HEAP_ALLOCATOR.lock().init(HEAP_START as *mut u8, HEAP_SIZE);
	}
}

/*
 * struct StaticBootFrameAllocator - Frame allocator using static array
 * @next: Index of next frame to allocate
 * @limit: Total number of frames available
 *
 * Allocates from the pre-populated BOOT_FRAMES array.
 */
pub struct StaticBootFrameAllocator {
	next: usize,
	limit: usize,
	free_runs: alloc::vec::Vec<(PhysFrame, usize)>,
	/* Only multiply owned fork pages need an entry. Protected by PAGE_ALLOC. */
	shared: alloc::vec::Vec<(PhysFrame, usize)>,
}

impl StaticBootFrameAllocator {
	/*
	 * new - Create a frame allocator
	 * @frame_count: Number of frames available in BOOT_FRAMES
	 */
	pub fn new(frame_count: usize) -> Self {
		StaticBootFrameAllocator {
			next: 0,
			limit: frame_count,
			free_runs: alloc::vec::Vec::new(),
			shared: alloc::vec::Vec::new(),
		}
	}

	/*
	 * alloc_contiguous - Allocate a physically contiguous run of frames
	 * @pages: Number of 4 KiB pages; must be non-zero
	 *
	 * Used for device rings and DMA buffers. The frames are removed from
	 * BOOT_FRAMES and are not visible to ordinary single-frame allocation.
	 */
	pub fn alloc_contiguous(&mut self, pages: usize) -> Option<PhysFrame> {
		if pages == 0 {
			return None;
		}
		for index in 0..self.free_runs.len() {
			let (start, count) = self.free_runs[index];
			if count < pages {
				continue;
			}
			self.free_runs.swap_remove(index);
			if count > pages {
				let rest = PhysFrame::containing_address(PhysAddr::new(
					start.start_address().as_u64() + (pages as u64) * 4096,
				));
				self.free_runs.push((rest, count - pages));
			}
			return Some(start);
		}
		let mut index = self.next;
		while index + pages <= self.limit {
			let Some(first) = (unsafe { BOOT_FRAMES[index] }) else {
				index += 1;
				continue;
			};
			let base = first.start_address().as_u64();
			let contiguous = (1..pages).all(|offset| {
				unsafe { BOOT_FRAMES[index + offset] }
					.map(|frame| frame.start_address().as_u64() == base + (offset as u64) * 4096)
					.unwrap_or(false)
			});
			if contiguous {
				for offset in 0..pages {
					unsafe { BOOT_FRAMES[index + offset] = None };
				}
				return Some(first);
			}
			index += 1;
		}
		None
	}

	/* release_contiguous - Return a DMA run previously taken by alloc_contiguous. */
	pub unsafe fn release_contiguous(&mut self, start: PhysFrame, pages: usize) {
		if pages != 0 {
			// Release into the DMA run list, not the single-frame bump allocator.
			self.free_runs.push((start, pages));
		}
	}

	/* Register a second or subsequent leaf before publishing the mapping. */
	pub(crate) fn retain_user_frame(&mut self, frame: PhysFrame) -> Option<()> {
		if let Some((_, count)) = self.shared.iter_mut().find(|(f, _)| *f == frame) {
			*count = count.checked_add(1)?;
		} else {
			self.shared.try_reserve(1).ok()?;
			self.shared.push((frame, 2));
		}
		Some(())
	}

	/* Called once per detached lower-half leaf, including partial fork rollback. */
	pub(crate) unsafe fn release_user_frame(&mut self, frame: PhysFrame) {
		if let Some(index) = self.shared.iter().position(|(f, _)| *f == frame) {
			self.shared[index].1 -= 1;
			if self.shared[index].1 == 1 {
				self.shared.swap_remove(index);
			}
			return;
		}
		unsafe { self.free_frame(frame) };
	}

	/* free_frame - Return an exclusively owned, unmapped boot frame. */
	pub unsafe fn free_frame(&mut self, frame: PhysFrame) {
		assert!(self.next > 0, "frame allocator underflow");
		self.next -= 1;
		assert!(unsafe { BOOT_FRAMES[self.next].is_none() });
		unsafe { BOOT_FRAMES[self.next] = Some(frame) };
	}

	pub fn free_count(&self) -> usize {
		self.limit - self.next
	}
}

unsafe impl FrameAllocator<Size4KiB> for StaticBootFrameAllocator {
	fn allocate_frame(&mut self) -> Option<PhysFrame> {
		while self.next < self.limit {
			unsafe {
				if let Some(frame) = BOOT_FRAMES[self.next].take() {
					self.next += 1;
					return Some(frame);
				}
			}
			self.next += 1;
		}
		None
	}
}
