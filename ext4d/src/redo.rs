/* One serialized IPC mutation per transaction. The partition tail is outside ext4.
 * Each log sector occupies its own 4 KiB unit, including the commit record. */
use super::*;
pub(super) struct Cell<T>(spin::Mutex<T>);

impl<T: Copy> Cell<T> {
	const fn new(value: T) -> Self { Self(spin::Mutex::new(value)) }
	pub(super) fn get(&self) -> T { *self.0.lock() }
	pub(super) fn set(&self, value: T) { *self.0.lock() = value; }
}

const BASE: u64 = 62464 * 2;
const SLOTS: usize = 56;
const MAGIC: &[u8; 8] = b"SERIXTX1";
const COMMIT: &[u8; 8] = b"COMMIT01";

pub struct Redo {
	enabled: Cell<bool>,
	pub(super) failed: Cell<bool>,
	count: Cell<usize>,
	targets: [Cell<u64>; SLOTS],
	data: [Cell<[u8; 512]>; SLOTS],
}

fn checksum(bytes: &[u8], seed: u32) -> u32 {
	bytes.iter().fold(seed, |hash, byte| (hash ^ *byte as u32).wrapping_mul(16777619))
}

impl Redo {
	pub const fn new() -> Self {
		Self {
			enabled: Cell::new(false),
			failed: Cell::new(false),
			count: Cell::new(0),
			targets: [const { Cell::new(0) }; SLOTS],
			data: [const { Cell::new([0; 512]) }; SLOTS],
		}
	}

	pub fn lookup(&self, sector: u64) -> Option<usize> {
		(0..self.count.get()).find(|&i| self.targets[i].get() == sector)
	}

	pub fn read(&self, sector: u64, buf: &mut [u8; 512]) -> bool {
		let Some(i) = self.lookup(sector) else { return false; };
		*buf = self.data[i].get();
		true
	}

	pub fn stage(&self, sector: u64, buf: &[u8; 512]) -> bool {
		let i = self.lookup(sector).unwrap_or(self.count.get());
		if i >= SLOTS || sector >= BASE || sector < 2 || self.failed.get() {
			self.failed.set(true);
			return false;
		}
		self.targets[i].set(sector);
		self.data[i].set(*buf);
		self.count.set(self.count.get().max(i + 1));
		true
	}

	pub fn enabled(&self) -> bool { self.enabled.get() }

	pub fn discard(&self) { self.count.set(0); }

	fn header(&self) -> [u8; 512] {
		let mut header = [0; 512];
		header[..8].copy_from_slice(COMMIT);
		header[8] = self.count.get() as u8;
		let mut hash = 2166136261;
		for i in 0..self.count.get() {
			let offset = 16 + 8 * i;
			header[offset..offset + 8].copy_from_slice(&self.targets[i].get().to_le_bytes());
			hash = checksum(&self.data[i].get(), hash);
		}
		hash = checksum(&header, hash);
		header[12..16].copy_from_slice(&hash.to_le_bytes());
		header
	}

	fn checkpoint(&self, dev: &FdBlockDev) -> bool {
		for i in 0..self.count.get() {
			if !dev.raw_write(self.targets[i].get(), &self.data[i].get()) { return false; }
		}
		dev.raw_write(BASE, &[0; 512])
	}

	pub fn commit(&self, dev: &FdBlockDev) -> bool {
		if self.count.get() == 0 { return true; }
		for i in 0..self.count.get() {
			if !dev.raw_write(BASE + 8 * (i as u64 + 1), &self.data[i].get()) { return false; }
		}
		dev.raw_write(BASE, &self.header()) && self.checkpoint(dev)
	}

	pub fn recover(&self, dev: &FdBlockDev, sb: &Superblock) -> bool {
		let mut header = [0; 512];
		if !dev.raw_read(0, &mut header) { return false; }
		if &header[..8] != MAGIC { return true; }
		if !sb.supports_live_mount() || sb.block_to_sector(sb.blocks_count_lo as u64) != BASE ||
			!dev.raw_read(BASE + SLOTS as u64 * 8, &mut header) ||
			!dev.raw_read(BASE, &mut header) { return false; }
		self.enabled.set(true);
		if header == [0; 512] { return true; }
		if &header[..8] != COMMIT || !(1..=SLOTS).contains(&(header[8] as usize)) {
			return false;
		}
		for i in 0..header[8] as usize {
			let offset = 16 + i * 8;
			let sector = u64::from_le_bytes(header[offset..offset + 8].try_into().unwrap());
			let mut data = [0; 512];
			if self.lookup(sector).is_some() || !dev.raw_read(BASE + (i as u64 + 1) * 8, &mut data)
				|| !self.stage(sector, &data) { return false; }
		}
		if header != self.header() || !self.checkpoint(dev) { return false; }
		self.discard();
		true
	}
}
