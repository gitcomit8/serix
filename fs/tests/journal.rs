use fs::{
	BlockDev,
	ext4::{journal, superblock::Superblock},
};
use std::{
	fs::OpenOptions,
	os::unix::fs::FileExt,
	sync::atomic::{AtomicUsize, Ordering},
};

struct Image {
	file: std::fs::File,
	writes: AtomicUsize,
	fail: usize,
}

impl BlockDev for Image {
	fn read_block(&self, sector: u64, buf: &mut [u8; 512]) -> bool {
		self.file.read_exact_at(buf, sector * 512).is_ok()
	}
	fn write_block(&self, sector: u64, buf: &[u8; 512]) -> bool {
		self.writes.fetch_add(1, Ordering::Relaxed) != self.fail
			&& self.file.write_all_at(buf, sector * 512).is_ok()
	}
	fn sector_count(&self) -> u64 {
		self.file.metadata().unwrap().len() / 512
	}
}

/* scripts/journal-smoke.py supplies disposable images only. */
#[test]
#[ignore = "requires the Linux journal fixture harness"]
fn linux_recovery() {
	let file = OpenOptions::new()
		.read(true)
		.write(true)
		.open(std::env::var("SERIX_COPY").unwrap())
		.unwrap();
	let fail = std::env::var("FAIL_AT")
		.ok()
		.map(|s| s.parse().unwrap())
		.unwrap_or(usize::MAX);
	let dev = Image {
		file,
		writes: AtomicUsize::new(0),
		fail,
	};
	let result = Superblock::read(&dev).and_then(|sb| journal::recover(&dev, sb));
	assert_eq!(result.is_some(), std::env::var_os("REJECT").is_none());
	let count = dev.writes.load(Ordering::Relaxed);
	if result.is_some() {
		journal::recover(&dev, Superblock::read(&dev).unwrap()).unwrap();
		assert_eq!(dev.writes.load(Ordering::Relaxed), count);
	} else if fail == usize::MAX {
		assert_eq!(count, 0);
	}
}
