use fs::ext4::superblock::Superblock;
use fs::ext4::bgdt::BgDescTable;
use fs::ext4::inode::Inode;
use fs::BlockDev;
use std::fs::File;
use std::os::unix::fs::FileExt;

struct FileDev { f: File, base: u64 }
impl BlockDev for FileDev {
	fn read_block(&self, sector: u64, buf: &mut [u8; 512]) -> bool {
		self.f.read_at(buf, (self.base + sector) * 512).is_ok()
	}
	fn write_block(&self, _s: u64, _b: &[u8; 512]) -> bool { false }
	fn sector_count(&self) -> u64 { 131072 }
}

fn main() {
	let path = std::env::args().nth(1).unwrap();
	let dev = FileDev { f: File::open(&path).unwrap(), base: 2048 };
	let sb = Superblock::read(&dev).unwrap();
	let bgdt = BgDescTable::read(&dev, &sb);
	let idx = Inode::read(&dev, &sb, &bgdt, 12).unwrap();
	for skip in [0u16, 4, 8, 12, 16, 19, 20, 24, 40, 56, 59, 60, 61] {
		let page = fs::ext4::dir::readdir_page(&dev, &sb, &bgdt, &idx, skip, 8);
		let names: Vec<&str> = page.iter().map(|(n, _)| n.as_str()).collect();
		eprintln!("skip={skip} len={} first={:?}", page.len(), names.first());
	}
	let full = fs::ext4::dir::readdir(&dev, &sb, &bgdt, &idx);
	eprintln!("full readdir len={}", full.len());
}
