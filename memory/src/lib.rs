/*
 * Memory Management
 *
 * Provides page table initialization and frame allocation for virtual memory.
 */

#![no_std]
extern crate alloc;
pub mod dma;
pub mod heap;
pub mod kstack;
pub mod slub;
pub mod vma;

pub const PAGE_SIZE: usize = 4096;

use alloc::boxed::Box;
use limine::memory_map::Entry;
use spin::{Mutex, Once};
use x86_64::registers::control::Cr3;
use x86_64::structures::paging::{FrameAllocator, Mapper, OffsetPageTable, Page, PageTable, PageTableFlags, PhysFrame, Size4KiB};
use x86_64::{PhysAddr, VirtAddr};

use crate::heap::StaticBootFrameAllocator;

/*
 * struct PageAllocator - Global page mapping resources
 * @mapper:     Active page table mapper
 * @frame_alloc: Physical frame allocator
 *
 * Stored globally so the SLUB allocator (and future subsystems)
 * can map new virtual pages without threading the mapper through
 * every call site.
 */
pub struct PageAllocator {
	pub mapper: OffsetPageTable<'static>,
	pub frame_alloc: StaticBootFrameAllocator,
}

pub static PAGE_ALLOC: Once<Mutex<PageAllocator>> = Once::new();

static HHDM_OFFSET: Once<VirtAddr> = Once::new();
static KERNEL_ROOT: Once<PhysFrame> = Once::new();

pub fn kernel_root() -> PhysFrame {
	*KERNEL_ROOT
		.get()
		.expect("kernel page table not initialized")
}

pub fn set_hhdm_offset(offset: VirtAddr) {
	HHDM_OFFSET.call_once(|| offset);
}

pub fn hhdm_offset() -> VirtAddr {
	*HHDM_OFFSET.get().expect("HHDM offset not set")
}

/*
 * init_page_allocator - Store mapper and frame allocator globally
 * @mapper:     OffsetPageTable for the active address space
 * @frame_alloc: Boot frame allocator with remaining frames
 *
 * Call after all early MMIO mappings are done. Transfers ownership
 * so the SLUB and other subsystems can allocate pages on demand.
 */
pub fn init_page_allocator(
	mapper: OffsetPageTable<'static>,
	frame_alloc: StaticBootFrameAllocator,
) {
	KERNEL_ROOT.call_once(|| Cr3::read().0);
	PAGE_ALLOC.call_once(|| {
		Mutex::new(PageAllocator {
			mapper,
			frame_alloc,
		})
	});
}

/*
 * active_level_table - Get mutable reference to active level-4 page table
 * @offset: Higher Half Direct Map offset
 *
 * Returns a mutable reference to the currently active page table.
 */
unsafe fn active_level_table(offset: VirtAddr) -> &'static mut PageTable {
	let (frame, _) = Cr3::read();
	let phys = frame.start_address().as_u64();
	let virt = offset.as_u64() + phys;
	&mut *(virt as *mut PageTable)
}

/*
 * init_offset_page_table - Initialize an OffsetPageTable
 * @offset: Higher Half Direct Map offset
 *
 * Creates an OffsetPageTable for manipulating virtual memory mappings.
 */
pub unsafe fn init_offset_page_table(offset: VirtAddr) -> OffsetPageTable<'static> {
	OffsetPageTable::new(active_level_table(offset), offset)
}

/*
 * map_mmio_region - Map a checked physical MMIO range into the HHDM
 * @phys_start: Physical address inside a device BAR or ACPI region
 * @size:       Minimum number of bytes that must be accessible
 *
 * Returns the HHDM virtual base for @phys_start. Existing mappings are
 * accepted; mapping failures are reported as None.
 */
pub unsafe fn map_mmio_region(phys_start: u64, size: u64) -> Option<VirtAddr> {
	if size == 0 {
		return None;
	}
	let hhdm = hhdm_offset().as_u64();
	let end_phys = phys_start.checked_add(size)?;
	let page_start = phys_start & !0xFFF;
	let page_end = (end_phys.checked_add(0xFFF)?) & !0xFFF;
	let mut guard = PAGE_ALLOC.get()?.lock();
	let PageAllocator { mapper, frame_alloc } = &mut *guard;
	let mut phys = page_start;
	while phys < page_end {
		let virt = VirtAddr::new(hhdm.checked_add(phys)?);
		let page = Page::<Size4KiB>::containing_address(virt);
		let frame = PhysFrame::containing_address(PhysAddr::new(phys));
		let flags = PageTableFlags::PRESENT | PageTableFlags::WRITABLE | PageTableFlags::NO_CACHE;
		match unsafe { mapper.map_to(page, frame, flags, frame_alloc) } {
			Ok(mapping) => mapping.flush(),
			/* Existing mappings (including a huge HHDM page) are usable. */
			Err(x86_64::structures::paging::mapper::MapToError::PageAlreadyMapped(_)) => {}
			Err(x86_64::structures::paging::mapper::MapToError::ParentEntryHugePage) => {}
			Err(_) => return None,
		}
		phys = phys.checked_add(4096)?;
	}
	Some(VirtAddr::new(hhdm.checked_add(phys_start)?))
}

/*
 * struct BootFrameAllocator - Frame allocator using heap-allocated array
 * @frames: Static slice of available physical frames
 * @next: Index of next frame to allocate
 *
 * Allocates physical frames from a pre-populated list.
 */
pub struct BootFrameAllocator {
	frames: &'static [PhysFrame],
	next: usize,
}

impl BootFrameAllocator {
	/*
	 * new - Create a frame allocator from memory map
	 * @memory_map: Array of Limine memory map entries
	 *
	 * Collects all usable physical frames from the memory map.
	 */
	pub fn new(memory_map: &[&Entry]) -> Self {
		let mut frames = alloc::vec::Vec::new();
		for region in memory_map
			.iter()
			.filter(|r| r.entry_type == limine::memory_map::EntryType::USABLE)
		{
			let start = region.base;
			let end = region.base + region.length;
			let start_frame = PhysFrame::containing_address(PhysAddr::new(start));
			let end_frame = PhysFrame::containing_address(PhysAddr::new(end - 1));
			for frame in PhysFrame::range_inclusive(start_frame, end_frame) {
				frames.push(frame);
			}
		}
		let boxed = frames.into_boxed_slice();
		let static_frames = Box::leak(boxed);
		BootFrameAllocator {
			frames: static_frames,
			next: 0,
		}
	}
}

unsafe impl FrameAllocator<Size4KiB> for BootFrameAllocator {
	fn allocate_frame(&mut self) -> Option<PhysFrame> {
		if self.next < self.frames.len() {
			let frame = self.frames[self.next];
			self.next += 1;
			Some(frame)
		} else {
			None
		}
	}
}

pub unsafe fn create_user_page_table(
	frame_allocator: &mut impl FrameAllocator<Size4KiB>,
	offset: VirtAddr,
) -> Option<PhysFrame> {
	let pml4_frame = frame_allocator.allocate_frame()?;
	let pml4_phys = pml4_frame.start_address();
	let pml4_virt = offset + pml4_phys.as_u64();

	let pml4_table = &mut *(pml4_virt.as_mut_ptr() as *mut PageTable);
	pml4_table.zero();

	let (active_frame, _) = Cr3::read();
	let active_phys = active_frame.start_address();
	let active_virt = offset + active_phys.as_u64();
	let active_table = &*(active_virt.as_ptr() as *const PageTable);

	for i in 256..512 {
		pml4_table[i] = active_table[i].clone();
	}
	Some(pml4_frame)
}

/*
 * create_mapper - Create a mapper for a specific page table
 * @pml4_frame: The physical frame of the target PML4
 * @offset: Physical memory offset (HHDM)
 *
 * Allows modifying a page table that isn't currently active (CR3).
 */
pub unsafe fn create_mapper(pml4_frame: PhysFrame, offset: VirtAddr) -> OffsetPageTable<'static> {
	let phys = pml4_frame.start_address().as_u64();
	let virt = offset + phys;
	let table = &mut *(virt.as_mut_ptr() as *mut PageTable);
	OffsetPageTable::new(table, offset)
}

/* Copy the private lower half. Only the explicitly selected image leaf
 * may be shared. The caller validates its permissions and lifetime. */
pub unsafe fn clone_user_page_table(
	source: PhysFrame,
	shared: Option<PhysFrame>,
	allocator: &mut StaticBootFrameAllocator,
) -> Option<PhysFrame> {
	use x86_64::structures::paging::PageTableFlags;
	unsafe fn copy_table(
		source: PhysFrame,
		target: PhysFrame,
		level: usize,
		count: usize,
		shared: Option<PhysFrame>,
		allocator: &mut StaticBootFrameAllocator,
	) -> Option<()> {
		let src = unsafe { &*(hhdm_offset() + source.start_address().as_u64()).as_ptr::<PageTable>() };
		let dst = unsafe { &mut *(hhdm_offset() + target.start_address().as_u64()).as_mut_ptr::<PageTable>() };
		for index in 0..count {
			let entry = &src[index];
			if !entry.flags().contains(PageTableFlags::PRESENT) { continue; }
			let old = entry.frame().ok()?;
			if level == 1 && Some(old) == shared {
				allocator.retain_user_frame(old)?;
				dst[index].set_frame(old, entry.flags());
				continue;
			}
			let new = allocator.allocate_frame()?;
			let new_ptr = (hhdm_offset() + new.start_address().as_u64()).as_mut_ptr::<u8>();
			if level == 1 {
				let old_ptr = (hhdm_offset() + old.start_address().as_u64()).as_ptr::<u8>();
				unsafe { core::ptr::copy_nonoverlapping(old_ptr, new_ptr, PAGE_SIZE) };
				dst[index].set_frame(new, entry.flags());
			} else {
				unsafe { new_ptr.write_bytes(0, PAGE_SIZE) };
				dst[index].set_frame(new, entry.flags());
				unsafe { copy_table(old, new, level - 1, 512, shared, allocator)? };
			}
		}
		Some(())
	}
	let target = unsafe { create_user_page_table(allocator, hhdm_offset())? };
	if unsafe { copy_table(source, target, 4, 256, shared, allocator) }.is_none() {
		unsafe { destroy_user_page_table(target, allocator) };
		return None;
	}
	Some(target)
}

/* destroy_user_page_table - Reclaim an inactive, exclusively owned user address space.
 * The upper half belongs to the shared kernel and is never traversed.
 * Fork-shared leaves release one reference per address space.
 */
pub unsafe fn destroy_user_page_table(root: PhysFrame, allocator: &mut StaticBootFrameAllocator) {
	use x86_64::structures::paging::PageTableFlags;

	unsafe fn reclaim_table(
		frame: PhysFrame,
		level: usize,
		entries: usize,
		allocator: &mut StaticBootFrameAllocator,
	) {
		let table = unsafe {
			&mut *(hhdm_offset() + frame.start_address().as_u64()).as_mut_ptr::<PageTable>()
		};
		for entry in table.iter_mut().take(entries) {
			if !entry.flags().contains(PageTableFlags::PRESENT) {
				continue;
			}
			let child = entry.frame().expect("unexpected huge user mapping");
			entry.set_unused();
			if level == 1 {
				unsafe { allocator.release_user_frame(child) };
			} else {
				unsafe { reclaim_table(child, level - 1, 512, allocator) };
			}
		}
		unsafe { allocator.free_frame(frame) };
	}

	assert_ne!(Cr3::read().0, root, "cannot reclaim active address space");
	unsafe { reclaim_table(root, 4, 256, allocator) };
}
