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
