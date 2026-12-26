use fs::BlockDev;
use std::alloc::{GlobalAlloc, Layout};
use std::fs::File;
use std::os::unix::fs::FileExt;
use std::sync::atomic::{AtomicUsize, Ordering};

/* Mimic ext4d: 64 KiB bump heap, dealloc no-op, null on exhaustion. */
const HEAP_SIZE: usize = 65536;
#[repr(align(16))]
struct HeapStorage([u8; HEAP_SIZE]);
static mut HEAP: HeapStorage = HeapStorage([0u8; HEAP_SIZE]);
static HEAP_POS: AtomicUsize = AtomicUsize::new(0);

struct Bump;
unsafe impl GlobalAlloc for Bump {
	unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
		let pos = HEAP_POS.load(Ordering::Relaxed);
		let aligned = (pos + layout.align() - 1) & !(layout.align() - 1);
		let new_pos = aligned + layout.size();
		if new_pos > HEAP_SIZE {
			eprintln!("ALLOC FAIL: pos={pos} align={a} size={s} new_pos={new_pos}",
				a = layout.align(), s = layout.size());
			return core::ptr::null_mut();
		}
		HEAP_POS.store(new_pos, Ordering::Relaxed);
		unsafe { core::ptr::addr_of_mut!(HEAP).cast::<u8>().add(aligned) }
	}
	unsafe fn dealloc(&self, _p: *mut u8, _l: Layout) {}
}
#[global_allocator]
static A: Bump = Bump;

struct FileDev {
	f: File,
	base: u64,
}
impl BlockDev for FileDev {
	fn read_block(&self, sector: u64, buf: &mut [u8; 512]) -> bool {
		self.f.read_at(buf, (self.base + sector) * 512).is_ok()
	}
	fn write_block(&self, _s: u64, _b: &[u8; 512]) -> bool {
		false
	}
	fn sector_count(&self) -> u64 {
		131072
	}
}

fn main() {
	eprintln!("heap after startup: {}", HEAP_POS.load(Ordering::Relaxed));
	let dev = FileDev {
		f: File::open(std::env::args().nth(1).unwrap()).unwrap(),
		base: 2048,
	};
	eprintln!("after open: {}", HEAP_POS.load(Ordering::Relaxed));
	let sb = fs::ext4::superblock::Superblock::read(&dev).unwrap();
	eprintln!("after sb: {}", HEAP_POS.load(Ordering::Relaxed));
	let bgdt = fs::ext4::bgdt::BgDescTable::read(&dev, &sb);
	eprintln!("after bgdt: {}", HEAP_POS.load(Ordering::Relaxed));
	let idx =
		fs::ext4::inode::Inode::read(&dev, &sb, &bgdt, 12).expect("indexed inode");
	eprintln!("after inode: {}", HEAP_POS.load(Ordering::Relaxed));
	let mut skip = 0usize;
	let mut page = 0usize;
	loop {
		eprintln!("pre-readdir page {page}: heap={}", HEAP_POS.load(Ordering::Relaxed));
		let page_entries = fs::ext4::dir::readdir_page(&dev, &sb, &bgdt, &idx, skip as u16, 8);
		eprintln!("post-readdir page {page}: heap={}", HEAP_POS.load(Ordering::Relaxed));
		let mut out_off = 1usize;
		let mut count = 0usize;
		for (name, _) in &page_entries {
			let nlen = name.as_bytes().len();
			if out_off + 6 + nlen > 128 {
				break;
			}
			out_off += 6 + nlen;
			count += 1;
		}
		let used = HEAP_POS.load(Ordering::Relaxed);
		eprintln!("page {page}: skip={skip} count={count} heap={used}/{HEAP_SIZE}");
		if count == 0 {
			eprintln!("PAGINATION COMPLETE");
			break;
		}
		skip += count;
		page += 1;
		if page > 40 {
			eprintln!("SAFETY STOP");
			break;
		}
	}
}