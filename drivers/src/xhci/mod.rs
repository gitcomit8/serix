/*
 * Native xHCI host controller. Register layout and ring protocol follow
 * Intel xHCI 1.2b, sections 4, 5 and 6.
 */

use alloc::vec::Vec;
use core::ptr::{read_volatile, write_volatile};
use core::sync::atomic::{Ordering, fence};
use spin::Mutex;
use x86_64::PhysAddr;
use x86_64::structures::paging::{FrameAllocator, PhysFrame, Size4KiB};

use crate::pci::{DeviceClass, PciDevice};

mod usb;

const PAGE_SIZE: usize = 4096;
const TRBS: usize = PAGE_SIZE / 16;
const MAX_CONTROLLERS: usize = 8;
const MAX_BAR_SIZE: u64 = 1024 * 1024;
const PORT_RW: u32 = (1 << 9) | (3 << 14) | (7 << 25);
const PORT_POWER: u32 = 1 << 9;
const CMD_RUN: u32 = 1;
const CMD_RESET: u32 = 2;
const STS_HALTED: u32 = 1;
const STS_NOT_READY: u32 = 1 << 11;
const STS_ERROR: u32 = (1 << 2) | (1 << 12);
const EVENT_COMMAND: u32 = 33;

static PENDING: Mutex<Vec<Registers>> = Mutex::new(Vec::new());
static CONTROLLERS: Mutex<Vec<Controller>> = Mutex::new(Vec::new());

/* A firmware PM timer avoids deadlines that shrink as more CPUs boot. */
fn wait_for(mut condition: impl FnMut() -> bool) -> bool {
	let deadline = hal::acpi_time::Deadline::after_ms(2000);
	for iteration in 0..50_000_000 {
		if condition() {
			return true;
		}
		if iteration % 128 == 0 && deadline.as_ref().is_some_and(|timer| timer.expired()) {
			break;
		}
		core::hint::spin_loop();
	}
	false
}

/* Use the PM timer for USB power/debounce/reset recovery delays when available. */
fn delay_ms(ms: u32) {
	let deadline = hal::acpi_time::Deadline::after_ms(ms);
	let start = apic::timer::ticks();
	for iteration in 0..20_000_000 {
		if iteration % 128 == 0 {
			let elapsed = deadline.as_ref().map_or_else(
				|| apic::timer::ticks().wrapping_sub(start) >= ms as u64 * 10,
				|timer| timer.expired(),
			);
			if elapsed {
				return;
			}
		}
		core::hint::spin_loop();
	}
}

#[derive(Clone, Copy)]
struct Registers {
	dev: PciDevice,
	base: u64,
	size: usize,
	op: usize,
	run: usize,
	doorbell: usize,
	slots: u8,
	ports: u8,
	context_size: usize,
	scratchpads: usize,
	address64: bool,
	ext: usize,
}

impl Registers {
	fn read(self, offset: usize) -> u32 {
		debug_assert!(offset + 4 <= self.size && offset % 4 == 0);
		unsafe { read_volatile((self.base + offset as u64) as *const u32) }
	}

	fn write(self, offset: usize, value: u32) {
		debug_assert!(offset + 4 <= self.size && offset % 4 == 0);
		unsafe { write_volatile((self.base + offset as u64) as *mut u32, value) }
	}

	fn write64(self, offset: usize, value: u64) {
		self.write(offset, value as u32);
		self.write(offset + 4, (value >> 32) as u32);
	}

	fn port(self, index: u8) -> usize {
		self.op + 0x400 + (index as usize - 1) * 16
	}

	fn port_write(self, index: u8, bits: u32) {
		let offset = self.port(index);
		self.write(offset, (self.read(offset) & PORT_RW) | bits);
	}

	/* Transfer firmware ownership before touching controller runtime state. */
	fn handoff(self) -> Result<(), &'static str> {
		let mut offset = self.ext;
		for _ in 0..256 {
			if offset == 0 {
				return Ok(());
			}
			if offset + 4 > self.size {
				return Err("invalid extended capability");
			}
			let header = self.read(offset);
			if header & 0xff == 1 {
				if offset + 8 > self.size {
					return Err("invalid legacy support capability");
				}
				self.write(offset, header | (1 << 24));
				if !wait_for(|| self.read(offset) & (1 << 16) == 0) {
					return Err("firmware ownership timeout");
				}
				/* Disable legacy SMI enables, acknowledge any pending SMI status. */
				let control = self.read(offset + 4);
				self.write(offset + 4, control & 0xe000_0000);
			}
			let next = ((header >> 8) & 0xff) as usize * 4;
			if next == 0 {
				return Ok(());
			}
			offset += next;
		}
		Err("extended capability chain too long")
	}

	fn halt(self) -> bool {
		self.write(self.op, 0);
		wait_for(|| self.read(self.op + 4) & STS_HALTED != 0)
	}

	fn reset(self) -> Result<(), &'static str> {
		self.handoff()?;
		if !wait_for(|| self.read(self.op + 4) & STS_NOT_READY == 0) || !self.halt() {
			return Err("controller halt timeout");
		}
		self.write(self.op, CMD_RESET);
		if !wait_for(|| {
			self.read(self.op) & CMD_RESET == 0 && self.read(self.op + 4) & STS_NOT_READY == 0
		}) {
			return Err("controller reset timeout");
		}
		if self.read(self.op + 8) & 1 == 0 {
			return Err("controller lacks 4 KiB page support");
		}
		unsafe { self.dev.enable_polled_dma() };
		Ok(())
	}
}

/* Map only an assigned memory BAR and validate the register ranges before use. */
pub unsafe fn discover(dev: PciDevice, map: &mut impl FnMut(u64, u64) -> *mut u8) {
	if dev.class() != DeviceClass::Xhci || PENDING.lock().len() >= MAX_CONTROLLERS {
		return;
	}
	let Some(bar) = dev.bar_info(0) else { return };
	let Some(size) = dev.memory_bar_size(0) else {
		hal::serial_println!("[xHCI] invalid BAR0");
		return;
	};
	if size < PAGE_SIZE as u64 || size > MAX_BAR_SIZE || bar.base % PAGE_SIZE as u64 != 0 {
		hal::serial_println!(
			"[xHCI] unsupported BAR0 aperture: {:#x} size={:#x}",
			bar.base,
			size
		);
		return;
	}
	dev.enable_memory_space();
	let base = map(bar.base, size) as u64;
	if base == 0 {
		return;
	}
	let read = |offset: usize| read_volatile((base + offset as u64) as *const u32);
	let cap = read(0);
	let hcs1 = read(4);
	let hcs2 = read(8);
	let hcc = read(0x10);
	let regs = Registers {
		dev,
		base,
		size: size as usize,
		op: (cap & 0xff) as usize,
		run: (read(0x18) & !31) as usize,
		doorbell: (read(0x14) & !3) as usize,
		slots: (hcs1 & 0xff) as u8,
		ports: (hcs1 >> 24) as u8,
		context_size: if hcc & (1 << 2) != 0 { 64 } else { 32 },
		scratchpads: (((hcs2 >> 21) & 0x1f) << 5 | ((hcs2 >> 27) & 0x1f)) as usize,
		address64: hcc & 1 != 0,
		ext: ((hcc >> 16) * 4) as usize,
	};
	if cap >> 16 < 0x96
		|| regs.op < 0x20
		|| regs.op % 4 != 0
		|| regs.slots == 0
		|| regs.ports == 0
		|| regs.op + 0x400 + regs.ports as usize * 16 > regs.size
		|| regs.run < 0x20
		|| regs.run + 0x40 > regs.size
		|| regs.doorbell < 0x20
		|| regs.doorbell + (regs.slots as usize + 1) * 4 > regs.size
		|| regs.scratchpads > PAGE_SIZE / 8
	{
		hal::serial_println!("[xHCI] unsupported controller register layout");
		return;
	}
	hal::serial_println!(
		"[xHCI] PCI {:02x}:{:02x}.{} version={:#x}, {} ports, {} slots, {} scratchpads, {}-byte contexts",
		dev.bus,
		dev.device,
		dev.function,
		cap >> 16,
		regs.ports,
		regs.slots,
		regs.scratchpads,
		regs.context_size
	);
	PENDING.lock().push(regs);
}

/* One DMA page. Published pages are freed only after controller/slot quiescence. */
struct DmaPage {
	phys: u64,
	virt: u64,
}

impl DmaPage {
	fn new(address64: bool) -> Result<Self, &'static str> {
		let mut alloc = memory::PAGE_ALLOC.get().ok_or("no frame allocator")?.lock();
		let frame = alloc.frame_alloc.allocate_frame().ok_or("no DMA frames")?;
		let phys = frame.start_address().as_u64();
		if !address64 && phys >= 1 << 32 {
			unsafe { alloc.frame_alloc.free_frame(frame) };
			return Err("32-bit DMA address unavailable");
		}
		let virt = memory::hhdm_offset().as_u64() + phys;
		unsafe { core::ptr::write_bytes(virt as *mut u8, 0, PAGE_SIZE) };
		Ok(Self { phys, virt })
	}

	fn write32(&self, offset: usize, value: u32) {
		debug_assert!(offset + 4 <= PAGE_SIZE && offset % 4 == 0);
		unsafe { write_volatile((self.virt + offset as u64) as *mut u32, value) };
	}

	fn write64(&self, offset: usize, value: u64) {
		self.write32(offset, value as u32);
		self.write32(offset + 4, (value >> 32) as u32);
	}

	fn read32(&self, offset: usize) -> u32 {
		debug_assert!(offset + 4 <= PAGE_SIZE && offset % 4 == 0);
		unsafe { read_volatile((self.virt + offset as u64) as *const u32) }
	}
}

impl Drop for DmaPage {
	fn drop(&mut self) {
		let frame = PhysFrame::<Size4KiB>::from_start_address(PhysAddr::new(self.phys)).unwrap();
		unsafe {
			memory::PAGE_ALLOC
				.get()
				.unwrap()
				.lock()
				.frame_alloc
				.free_frame(frame)
		};
	}
}

#[derive(Clone, Copy)]
struct Trb {
	parameter: u64,
	status: u32,
	control: u32,
}

impl Trb {
	fn kind(self) -> u32 {
		(self.control >> 10) & 0x3f
	}
	fn completion(self) -> u32 {
		self.status >> 24
	}
}

struct Ring {
	page: DmaPage,
	index: usize,
	cycle: bool,
}

impl Ring {
	fn new(address64: bool) -> Result<Self, &'static str> {
		let page = DmaPage::new(address64)?;
		Ok(Self {
			page,
			index: 0,
			cycle: true,
		})
	}

	fn write_trb(&self, index: usize, trb: Trb) {
		let offset = index * 16;
		self.page.write64(offset, trb.parameter);
		self.page.write32(offset + 8, trb.status);
		fence(Ordering::Release);
		self.page
			.write32(offset + 12, trb.control | self.cycle as u32);
	}

	/* Producer rings reserve their last TRB for a link with toggle-cycle. */
	fn push(&mut self, trb: Trb) -> u64 {
		let address = self.page.phys + (self.index * 16) as u64;
		self.write_trb(self.index, trb);
		self.index += 1;
		if self.index == TRBS - 1 {
			self.write_trb(
				self.index,
				Trb {
					parameter: self.page.phys,
					status: 0,
					control: (6 << 10) | 2 | (trb.control & (1 << 4)),
				},
			);
			self.index = 0;
			self.cycle = !self.cycle;
		}
		address
	}

	fn pop_event(&mut self) -> Option<Trb> {
		let offset = self.index * 16;
		let control = self.page.read32(offset + 12);
		if control & 1 != self.cycle as u32 {
			return None;
		}
		fence(Ordering::Acquire);
		let trb = Trb {
			parameter: self.page.read32(offset) as u64
				| ((self.page.read32(offset + 4) as u64) << 32),
			status: self.page.read32(offset + 8),
			control,
		};
		self.index += 1;
		if self.index == TRBS {
			self.index = 0;
			self.cycle = !self.cycle;
		}
		Some(trb)
	}
}

struct Controller {
	regs: Registers,
	dcbaa: DmaPage,
	command: Ring,
	events: Ring,
	erst: DmaPage,
	_scratch: Vec<DmaPage>,
	devices: Vec<usb::Device>,
	attempted: [bool; 256],
	last_scan: u64,
	failed: bool,
}

impl Controller {
	fn new(regs: Registers) -> Result<Self, &'static str> {
		regs.reset()?;
		let dcbaa = DmaPage::new(regs.address64)?;
		let command = Ring::new(regs.address64)?;
		let events = Ring::new(regs.address64)?;
		let erst = DmaPage::new(regs.address64)?;
		let mut scratch = Vec::new();
		if regs.scratchpads != 0 {
			let array = DmaPage::new(regs.address64)?;
			for index in 0..regs.scratchpads {
				let page = DmaPage::new(regs.address64)?;
				array.write64(index * 8, page.phys);
				scratch.push(page);
			}
			dcbaa.write64(0, array.phys);
			scratch.push(array);
		}
		erst.write64(0, events.page.phys);
		erst.write32(8, TRBS as u32);
		let mut controller = Self {
			regs,
			dcbaa,
			command,
			events,
			erst,
			_scratch: scratch,
			devices: Vec::new(),
			attempted: [false; 256],
			last_scan: 0,
			failed: false,
		};
		fence(Ordering::Release);
		regs.write(regs.op + 0x38, regs.slots as u32);
		regs.write64(regs.op + 0x30, controller.dcbaa.phys);
		regs.write64(regs.op + 0x18, controller.command.page.phys | 1);
		regs.write(regs.run + 0x20, 0); // Interrupter 0: poll events, interrupt disabled.
		regs.write(regs.run + 0x28, 1);
		regs.write64(regs.run + 0x30, controller.erst.phys);
		regs.write64(regs.run + 0x38, controller.events.page.phys);
		regs.write(regs.op, CMD_RUN);
		if !wait_for(|| regs.read(regs.op + 4) & STS_HALTED == 0)
			|| controller
				.command(Trb {
					parameter: 0,
					status: 0,
					control: 23 << 10,
				})
				.is_err()
		{
			if !regs.halt() {
				/* The controller may still own the DMA pages. */
				core::mem::forget(controller);
			}
			return Err("controller start/command completion failed");
		}
		for port in 1..=regs.ports {
			regs.port_write(port, PORT_POWER);
		}
		Ok(controller)
	}

	fn event(&mut self) -> Option<Trb> {
		let event = self.events.pop_event()?;
		self.regs.write64(
			self.regs.run + 0x38,
			self.events.page.phys + (self.events.index * 16) as u64 | 8,
		);
		Some(event)
	}

	fn command(&mut self, trb: Trb) -> Result<Trb, &'static str> {
		let address = self.command.push(trb);
		fence(Ordering::SeqCst);
		self.regs.write(self.regs.doorbell, 0);
		let mut result = None;
		let completed = wait_for(|| {
			while let Some(event) = self.event() {
				if event.kind() == EVENT_COMMAND && event.parameter == address {
					result = Some(event);
					return true;
				}
				self.handle_event(event);
			}
			self.regs.read(self.regs.op + 4) & STS_ERROR != 0
		});
		if !completed || result.is_none() {
			self.failed = true;
			return Err("command timeout");
		}
		result
			.filter(|event| event.completion() == 1)
			.ok_or("command failed")
	}
}

/* Start controllers after the boot timer and DMA allocator are available. */
pub fn start() {
	for regs in core::mem::take(&mut *PENDING.lock()) {
		match Controller::new(regs) {
			Ok(mut controller) => {
				delay_ms(100);
				let powered = (1..=regs.ports)
					.filter(|&port| regs.read(regs.port(port)) & PORT_POWER != 0)
					.count();
				hal::serial_println!(
					"[xHCI] running, command ring verified, {}/{} root ports powered",
					powered,
					regs.ports
				);
				graphics::kprintln!("[xHCI] {}/{} root ports powered", powered, regs.ports);
				controller.scan_ports();
				controller.last_scan = apic::timer::ticks();
				CONTROLLERS.lock().push(controller);
			}
			Err(error) => {
				hal::serial_println!("[xHCI] {}", error);
				graphics::kprintln!("[xHCI] {}", error);
			}
		}
	}
}

/* Drain transfer events from the console input path, without local preemption. */
pub fn poll() {
	x86_64::instructions::interrupts::without_interrupts(|| {
		let Some(mut controllers) = CONTROLLERS.try_lock() else {
			return;
		};
		let now = apic::timer::ticks();
		for controller in controllers
			.iter_mut()
			.filter(|controller| !controller.failed)
		{
			for _ in 0..TRBS {
				let Some(event) = controller.event() else {
					break;
				};
				controller.handle_event(event);
			}
			if now.wrapping_sub(controller.last_scan) >= 64 {
				controller.last_scan = now;
				controller.scan_ports();
			}
		}
	});
}

/* Report active controllers and keyboards after boot diagnostics. */
pub fn keyboard_status() -> (usize, usize) {
	let controllers = CONTROLLERS.lock();
	let active = controllers.iter().filter(|controller| !controller.failed);
	(
		active.clone().count(),
		active.map(|controller| controller.devices.len()).sum(),
	)
}
