/* ACPI PM timer: independent 3.579545 MHz counter for short hardware deadlines. */

use spin::Once;

#[derive(Clone, Copy)]
struct Timer {
	port: u16,
	mask: u32,
}

static TIMER: Once<Timer> = Once::new();

impl Timer {
	fn read(self) -> u32 {
		(unsafe { crate::io::inl(self.port) }) & self.mask
	}
}

/* Only firmware-validated I/O resources may be supplied here. */
pub fn initialize(port: u16, wide: bool) -> bool {
	let timer = Timer {
		port,
		mask: if wide { u32::MAX } else { 0x00ff_ffff },
	};
	let initial = timer.read();
	for _ in 0..1024 {
		if timer.read() != initial {
			TIMER.call_once(|| timer);
			return true;
		}
		core::hint::spin_loop();
	}
	false
}

pub struct Deadline {
	timer: Timer,
	start: u32,
	ticks: u32,
}

impl Deadline {
	/* All intervals are shorter than one wrap of the 24-bit PM timer. */
	pub fn after_ms(ms: u32) -> Option<Self> {
		if ms > 4000 {
			return None;
		}
		let timer = *TIMER.get()?;
		let ticks = (3_579_545u64 * ms as u64).div_ceil(1000) as u32;
		Some(Self {
			timer,
			start: timer.read(),
			ticks,
		})
	}

	fn elapsed_ticks(&self) -> u32 {
		self.timer.read().wrapping_sub(self.start) & self.timer.mask
	}

	pub fn elapsed_us(&self) -> u64 {
		self.elapsed_ticks() as u64 * 1_000_000 / 3_579_545
	}

	pub fn expired(&self) -> bool {
		self.elapsed_ticks() >= self.ticks
	}
}

/* Extend the wrapping PM counter with a single writer on the BSP timer interrupt.
 * Sampling must continue at least once per 24-bit wrap (about 4.68 seconds). */
static ELAPSED: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);

pub fn sample_bsp() {
	use core::sync::atomic::{AtomicU32, Ordering};
	static PREVIOUS: AtomicU32 = AtomicU32::new(0);
	static STARTED: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);
	if let Some(timer) = TIMER.get() {
		let now = timer.read();
		let previous = PREVIOUS.swap(now, Ordering::Relaxed);
		if STARTED.swap(true, Ordering::Relaxed) {
			let delta = now.wrapping_sub(previous) & timer.mask;
			ELAPSED.fetch_add(delta as u64, Ordering::Relaxed);
		}
	}
}

/* Monotonic time for protocol timers, independent of wall-clock adjustments. */
pub fn milliseconds() -> Option<u64> {
	TIMER.get()?;
	let ticks = ELAPSED.load(core::sync::atomic::Ordering::Relaxed);
	Some((ticks as u128 * 1000 / 3_579_545) as u64)
}

static UNIX_OFFSET: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);

/* The monotonic counter is never stepped. Zero offset denotes an unset clock. */
pub fn set_wall_ms(unix_ms: u64) -> bool {
	let Some(now) = milliseconds() else { return false };
	if unix_ms <= now || unix_ms > 253_402_300_799_999 {
		return false;
	}
	UNIX_OFFSET.store(unix_ms - now, core::sync::atomic::Ordering::Release);
	true
}

pub fn wall_ms() -> Option<u64> {
	let base = UNIX_OFFSET.load(core::sync::atomic::Ordering::Acquire);
	(base != 0).then_some(base + milliseconds()?)
}
