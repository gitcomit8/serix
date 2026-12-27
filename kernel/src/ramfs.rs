/* Frame-backed volatile files sharing a filesystem-wide data quota. */
use alloc::{sync::Arc, vec::Vec};
use core::sync::atomic::{AtomicUsize, Ordering};
use spin::{Mutex, Once};
use vfs::{FileType, INode};
use x86_64::structures::paging::{FrameAllocator, PhysFrame, Size4KiB};

const PAGE_SIZE: usize = 4096;
static LIMIT: Once<usize> = Once::new();
static USED: AtomicUsize = AtomicUsize::new(0);

/* Mount an empty filesystem with a quota of one eighth of usable RAM. */
pub fn mount() {
	let usable = crate::MMAP_REQ
		.get_response()
		.unwrap()
		.entries()
		.iter()
		.filter(|entry| entry.entry_type == limine::memory_map::EntryType::USABLE)
		.map(|entry| entry.length)
		.sum::<u64>() as usize;
	let limit = usable / 8 / PAGE_SIZE;
	LIMIT.call_once(|| limit);
	vfs::mount(
		"/ramfs",
		Arc::new(vfs::RamDir::with_file_factory("ramfs", |_| {
			Arc::new(FrameFile(Mutex::new(FileData {
				frames: Vec::new(),
				len: 0,
			})))
		})),
	);
	hal::serial_println!("[ramfs] data quota {} bytes", limit * PAGE_SIZE);
}

struct FileData {
	frames: Vec<PhysFrame<Size4KiB>>,
	len: usize,
}

impl FileData {
	/* Grow atomically, returning every staged frame if allocation fails. */
	fn grow(&mut self, end: usize) -> bool {
		let pages = end.div_ceil(PAGE_SIZE);
		if pages <= self.frames.len() {
			return true;
		}
		let additional = pages - self.frames.len();
		let mut allocator = memory::PAGE_ALLOC.get().unwrap().lock();
		if additional
			> LIMIT
				.get()
				.unwrap()
				.saturating_sub(USED.load(Ordering::Relaxed))
			|| additional > allocator.frame_alloc.free_count()
			|| self.frames.try_reserve_exact(additional).is_err()
		{
			return false;
		}
		let original = self.frames.len();
		for _ in 0..additional {
			let Some(frame) = allocator.frame_alloc.allocate_frame() else {
				for frame in self.frames.drain(original..) {
					unsafe { allocator.frame_alloc.free_frame(frame) };
				}
				return false;
			};
			unsafe { frame_ptr(frame).write_bytes(0, PAGE_SIZE) };
			self.frames.push(frame);
		}
		USED.fetch_add(additional, Ordering::Relaxed);
		true
	}

	/* Release the data once the file is truncated or its last reference closes. */
	fn clear(&mut self) {
		let mut allocator = memory::PAGE_ALLOC.get().unwrap().lock();
		USED.fetch_sub(self.frames.len(), Ordering::Relaxed);
		for frame in core::mem::take(&mut self.frames) {
			unsafe { allocator.frame_alloc.free_frame(frame) };
		}
		self.len = 0;
	}
}

fn frame_ptr(frame: PhysFrame<Size4KiB>) -> *mut u8 {
	(memory::hhdm_offset() + frame.start_address().as_u64()).as_mut_ptr()
}

struct FrameFile(Mutex<FileData>);

impl INode for FrameFile {
	fn metadata(&self) -> FileType {
		FileType::File
	}

	fn size(&self) -> usize {
		self.0.lock().len
	}

	fn truncate(&self) -> Result<(), &'static str> {
		self.0.lock().clear();
		Ok(())
	}

	fn read(&self, offset: usize, buf: &mut [u8]) -> usize {
		let data = self.0.lock();
		let len = buf.len().min(data.len.saturating_sub(offset));
		let mut done = 0;
		while done < len {
			let position = offset + done;
			let within = position % PAGE_SIZE;
			let n = (len - done).min(PAGE_SIZE - within);
			unsafe {
				core::ptr::copy_nonoverlapping(
					frame_ptr(data.frames[position / PAGE_SIZE]).add(within),
					buf.as_mut_ptr().add(done),
					n,
				);
			}
			done += n;
		}
		len
	}

	fn write(&self, offset: usize, buf: &[u8]) -> usize {
		let Some(end) = offset.checked_add(buf.len()) else {
			return 0;
		};
		if buf.is_empty() {
			return 0;
		}
		let mut data = self.0.lock();
		if !data.grow(end) {
			return 0;
		}
		let mut done = 0;
		while done < buf.len() {
			let position = offset + done;
			let within = position % PAGE_SIZE;
			let n = (buf.len() - done).min(PAGE_SIZE - within);
			unsafe {
				core::ptr::copy_nonoverlapping(
					buf.as_ptr().add(done),
					frame_ptr(data.frames[position / PAGE_SIZE]).add(within),
					n,
				);
			}
			done += n;
		}
		data.len = data.len.max(end);
		done
	}
}

impl Drop for FrameFile {
	fn drop(&mut self) {
		self.0.get_mut().clear();
	}
}
