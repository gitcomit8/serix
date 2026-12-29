/*
 * nvme.rs - Generic polled NVMe controller driver
 *
 * Uses the NVMe class match, firmware-assigned BAR, admin queues, one I/O
 * queue, and owned DMA buffers. INTx/MSI are masked; completions are polled
 * with a bounded timeout so a stalled device cannot hang the kernel.
 */

use core::ptr::{read_volatile, write_volatile};
use core::sync::atomic::{Ordering, fence};
use hal::{acpi_time::Deadline, serial_println};
use memory::dma::DmaRegion;
use spin::{Mutex, Once};

use crate::pci::PciDevice;

const MAX_NVME: usize = 4;
const ADMIN_ENTRIES_DEFAULT: usize = 32;
const IO_ENTRIES_DEFAULT: usize = 64;

const REG_CAP: usize = 0x00;
const REG_CC: usize = 0x14;
const REG_CSTS: usize = 0x1C;
const REG_AQA: usize = 0x24;
const REG_ASQ: usize = 0x28;
const REG_ACQ: usize = 0x30;
const REG_INTMS: usize = 0x0C;

const CC_EN: u32 = 1 << 0;
const CSTS_RDY: u32 = 1 << 0;
const CSTS_CFS: u32 = 1 << 1;

const OPCODE_FLUSH: u8 = 0x00;
const OPCODE_WRITE: u8 = 0x01;
const OPCODE_READ: u8 = 0x02;
const OPCODE_CREATE_SQ: u8 = 0x01;
const OPCODE_CREATE_CQ: u8 = 0x05;
const OPCODE_IDENTIFY: u8 = 0x06;

mod smoke;

const COMMAND_MS: u32 = 2000;
const SMOKE: bool = option_env!("SERIX_NVME_TEST").is_some();

enum CommandError {
	Completed(u16),
	Uncertain,
	Timeout,
}

struct Queue {
	sq: DmaRegion,
	cq: DmaRegion,
	size: u16,
	tail: u16,
	head: u16,
	phase: bool,
	qid: u16,
	doorbell: *mut u8,
	stride: usize,
	cid: u16,
}

unsafe impl Send for Queue {}

impl Queue {
	fn new(
		mut sq: DmaRegion,
		mut cq: DmaRegion,
		size: u16,
		qid: u16,
		doorbell: *mut u8,
		stride: usize,
	) -> Self {
		sq.zero();
		cq.zero();
		Self {
			sq,
			cq,
			size,
			tail: 0,
			head: 0,
			phase: true,
			qid,
			doorbell,
			stride,
			cid: 0,
		}
	}

	fn sq_phys(&self) -> u64 {
		self.sq.phys().as_u64()
	}

	fn cq_phys(&self) -> u64 {
		self.cq.phys().as_u64()
	}

	unsafe fn ring_sq(&self, value: u16) {
		let offset = (2 * self.qid as usize) * self.stride;
		unsafe { write_volatile(self.doorbell.add(offset) as *mut u32, value as u32) };
	}

	unsafe fn ring_cq(&self, value: u16) {
		let offset = (2 * self.qid as usize + 1) * self.stride;
		unsafe { write_volatile(self.doorbell.add(offset) as *mut u32, value as u32) };
	}

	/* Return a consumed completion slot to the controller. */
	fn advance_completion(&mut self) {
		self.head = (self.head + 1) % self.size;
		if self.head == 0 {
			self.phase = !self.phase;
		}
		unsafe { self.ring_cq(self.head) };
		fence(Ordering::SeqCst);
	}

	#[allow(clippy::too_many_arguments)]
	unsafe fn command(
		&mut self,
		opcode: u8,
		nsid: u32,
		prp1: u64,
		cdw10: u32,
		cdw11: u32,
		cdw12: u32,
		cdw13: u32,
	) -> Result<(), CommandError> {
		self.cid = self.cid.wrapping_add(1);
		if self.cid == 0 {
			self.cid = 1;
		}
		let cid = self.cid;
		let deadline = Deadline::after_ms(COMMAND_MS);
		let offset = self.tail as usize * 64;
		let base = self.sq.as_mut_ptr();
		unsafe {
			core::ptr::write_bytes(base.add(offset), 0, 64);
			let p = base.add(offset) as *mut u32;
			write_volatile(p.add(0), opcode as u32 | ((cid as u32) << 16));
			write_volatile(p.add(1), nsid);
			write_volatile(p.add(6), (prp1 & 0xFFFF_FFFF) as u32);
			write_volatile(p.add(7), (prp1 >> 32) as u32);
			write_volatile(p.add(10), cdw10);
			write_volatile(p.add(11), cdw11);
			write_volatile(p.add(12), cdw12);
			write_volatile(p.add(13), cdw13);
		}
		fence(Ordering::SeqCst);
		self.tail = (self.tail + 1) % self.size;
		crate::submitted();
		unsafe { self.ring_sq(self.tail) };

		let mut spins = 0usize;
		while spins < 60_000_000 {
			if spins % 256 == 0 && deadline.as_ref().is_some_and(Deadline::expired) {
				break;
			}
			let offset = self.head as usize * 16;
			let base = self.cq.as_ptr();
			let dword3 = unsafe { read_volatile(base.add(offset + 12) as *const u32) };
			let status_field = (dword3 >> 16) as u16;
			let entry_phase = status_field & 1 != 0;
			if entry_phase == self.phase {
				let done_cid = (dword3 & 0xFFFF) as u16;
				let raw = status_field >> 1;
				if SMOKE && self.qid == 1 {
					serial_println!(
						"[NVMe] op={} cid={} status={:#x} elapsed_us={}",
						opcode, done_cid, raw,
						deadline.as_ref().map_or(0, Deadline::elapsed_us)
					);
				}
				let sc = (raw & 0xFF) as u8;
				let sct = ((raw >> 8) & 0x7) as u8;
				self.advance_completion();
				if done_cid != cid {
					serial_println!(
						"[NVMe] completion CID mismatch: got {} expected {}",
						done_cid,
						cid
					);
					return Err(CommandError::Uncertain);
				}
				crate::completed();
				if sct != 0 || sc != 0 {
					serial_println!("[NVMe] command opcode {:#x} status sct={} sc={}", opcode, sct, sc);
					return Err(CommandError::Completed(raw));
				}
				return Ok(());
			}
			spins += 1;
			core::hint::spin_loop();
		}
		serial_println!(
			"[NVMe] timeout queue={} op={} cid={} spins={} elapsed_us={:?}",
			self.qid, opcode, cid, spins, deadline.as_ref().map(Deadline::elapsed_us)
		);
		Err(CommandError::Timeout)
	}
}

pub struct NvmeController {
	regs: *mut u8,
	admin: Queue,
	io: Queue,
	io_buf: DmaRegion,
	nsid: u32,
	lba_size: u32,
	nsze: u64,
	failed: bool,
	late_read: bool,
}

unsafe impl Send for NvmeController {}

static CONTROLLERS: [Once<Mutex<NvmeController>>; MAX_NVME] =
	[const { Once::new() }; MAX_NVME];

unsafe fn rd32(base: *mut u8, offset: usize) -> u32 {
	unsafe { read_volatile(base.add(offset) as *const u32) }
}
unsafe fn wr32(base: *mut u8, offset: usize, value: u32) {
	unsafe { write_volatile(base.add(offset) as *mut u32, value) };
}
unsafe fn rd64(base: *mut u8, offset: usize) -> u64 {
	unsafe { read_volatile(base.add(offset) as *const u64) }
}
unsafe fn wr64(base: *mut u8, offset: usize, value: u64) {
	unsafe { write_volatile(base.add(offset) as *mut u64, value) };
}

fn wait_spin(mut condition: impl FnMut() -> bool, spins: usize) -> bool {
	for _ in 0..spins {
		if condition() {
			return true;
		}
		core::hint::spin_loop();
	}
	false
}

impl NvmeController {
	unsafe fn init(dev: PciDevice) -> Option<Self> {
		let bar = unsafe { dev.bar_info(0) }?;
		if bar.kind == crate::pci::BarKind::Io || bar.base == 0 {
			return None;
		}
		let first_virt = unsafe { memory::map_mmio_region(bar.base, 4096)? };
		let regs0: *mut u8 = first_virt.as_mut_ptr();
		let cap = unsafe { rd64(regs0, REG_CAP) };
		let mqes = (cap & 0xFFFF) as usize;
		let dstrd = ((cap >> 32) & 0xF) as usize;
		let css = ((cap >> 37) & 0xFF) as u8;
		let mpsmin = ((cap >> 48) & 0xF) as u8;
		if css & 1 == 0{
			serial_println!("[NVMe] controller does not support NVM command set");
			return None;
		}
		if mpsmin != 0 {
			serial_println!("[NVMe] memory page size >4 KiB unsupported (MPSMIN={})", mpsmin);
			return None;
		}
		let stride = 4usize << dstrd;
		let needed = (0x1000usize + 4 * stride).max(0x2000) as u64;
		let virt = unsafe { memory::map_mmio_region(bar.base, needed)? };
		let regs: *mut u8 = virt.as_mut_ptr();
		let doorbell = unsafe { regs.add(0x1000) };
		unsafe { dev.enable_bus_master() };

		unsafe { wr32(regs, REG_INTMS, 0xFFFF_FFFF) };
		let cc = unsafe { rd32(regs, REG_CC) };
		if cc & CC_EN != 0 {
			unsafe { wr32(regs, REG_CC, cc & !CC_EN) };
			if !wait_spin(|| unsafe { rd32(regs, REG_CSTS) & CSTS_RDY == 0 }, 50_000_000) {
				serial_println!("[NVMe] controller disable timeout");
				return None;
			}
		}
		let admin_entries = (ADMIN_ENTRIES_DEFAULT.min(mqes + 1)).max(2) as u16;
		let io_entries = (IO_ENTRIES_DEFAULT.min(mqes + 1)).max(2) as u16;
		let admin_sq = DmaRegion::alloc(1)?;
		let admin_cq = DmaRegion::alloc(1)?;
		let io_sq = DmaRegion::alloc(1)?;
		let io_cq = DmaRegion::alloc(1)?;
		let io_buf = DmaRegion::alloc(1)?;
		let admin = Queue::new(admin_sq, admin_cq, admin_entries, 0, doorbell, stride);
		let io = Queue::new(io_sq, io_cq, io_entries, 1, doorbell, stride);

		let aqa = ((admin_entries - 1) as u32) | (((admin_entries - 1) as u32) << 16);
		unsafe {
			wr32(regs, REG_AQA, aqa);
			wr64(regs, REG_ASQ, admin.sq_phys());
			wr64(regs, REG_ACQ, admin.cq_phys());
			fence(Ordering::SeqCst);
			let cc = CC_EN | (6 << 16) | (4 << 20);
			wr32(regs, REG_CC, cc);
		}
		let mut controller = Self {
			regs,
			admin,
			io,
			io_buf,
			nsid: 0,
			lba_size: 0,
			nsze: 0,
			failed: false,
			late_read: false,
		};
		if controller.configure().is_none() {
			/* Even failed probe commands may still own the queues and staging page. */
			unsafe { wr32(regs, REG_CC, 0) };
			if !wait_spin(|| unsafe { rd32(regs, REG_CSTS) & CSTS_RDY == 0 }, 50_000_000) {
				serial_println!("[NVMe] failed to quiesce probe, retaining DMA");
				core::mem::forget(controller);
			}
			return None;
		}
		Some(controller)
	}

	/* Keep all DMA in the controller until it is safe to release on probe failure. */
	fn configure(&mut self) -> Option<()> {
		let regs = self.regs;
		let admin = &mut self.admin;
		let io = &self.io;
		let io_entries = io.size;
		if !wait_spin(
			|| unsafe {
				let csts = rd32(regs, REG_CSTS);
				csts & CSTS_RDY != 0 && csts & CSTS_CFS == 0
			},
			80_000_000,
		) {
			let csts = unsafe { rd32(regs, REG_CSTS) };
			serial_println!("[NVMe] controller enable timeout CSTS={:#x}", csts);
			return None;
		}

		/* Identify Controller to confirm basic queue support and namespace count. */
		let identify = &mut self.io_buf;
		identify.zero();
		unsafe {
			admin
				.command(OPCODE_IDENTIFY, 0, identify.phys().as_u64(), 1, 0, 0, 0)
				.ok()?;
		}
		let data = unsafe { core::slice::from_raw_parts(identify.as_ptr(), 4096) };
		let sqes = data[512];
		let cqes = data[513];
		if (sqes >> 4) < 6 || (cqes >> 4) < 4 {
			serial_println!("[NVMe] queue entry size unsupported SQES={:#x} CQES={:#x}", sqes, cqes);
			return None;
		}
		let nn = u32::from_le_bytes([data[516], data[517], data[518], data[519]]);
		if nn == 0 {
			serial_println!("[NVMe] no namespaces");
			return None;
		}

		let mut selected: Option<(u32, u32, u64)> = None;
		for nsid in 1..=nn.min(16) {
			identify.zero();
			let result = unsafe {
				admin.command(OPCODE_IDENTIFY, nsid, identify.phys().as_u64(), 0, 0, 0, 0)
			};
			match result {
				Ok(()) => {}
				Err(CommandError::Completed(_)) => continue,
				Err(CommandError::Uncertain | CommandError::Timeout) => return None,
			}
			let ns = unsafe { core::slice::from_raw_parts(identify.as_ptr(), 4096) };
			let nsze = u64::from_le_bytes(ns[0..8].try_into().ok()?);
			if nsze == 0 {
				continue;
			}
			let nlbaf = ns[25] as usize;
			let flbas = ns[26] & 0x0F;
			if flbas as usize > nlbaf {
				continue;
			}
			let fmt = 128 + (flbas as usize) * 4;
			if fmt + 4 > ns.len() {
				continue;
			}
			let ms = u16::from_le_bytes([ns[fmt], ns[fmt + 1]]);
			let lbads = ns[fmt + 2];
			if ms != 0 || !(lbads == 9 || lbads == 12) {
				serial_println!(
					"[NVMe] namespace {} format unsupported (MS={} LBADS={})",
					nsid,
					ms,
					lbads
				);
				continue;
			}
			selected = Some((nsid, 1u32 << lbads, nsze));
			break;
		}
		let Some((nsid, lba_size, nsze)) = selected else {
			serial_println!("[NVMe] no supported active namespace");
			return None;
		};

		/* Create one I/O completion queue and one submission queue. */
		let qid = 1u32;
		unsafe {
			admin
				.command(
					OPCODE_CREATE_CQ,
					0,
					io.cq_phys(),
					qid | (((io_entries - 1) as u32) << 16),
					1, /* physically contiguous, interrupts disabled */
					0,
					0,
				)
				.ok()?;
			admin
				.command(
					OPCODE_CREATE_SQ,
					0,
					io.sq_phys(),
					qid | (((io_entries - 1) as u32) << 16),
					1 | (qid << 16), /* physically contiguous, CQID=1 */
					0,
					0,
				)
				.ok()?;
		}
		serial_println!(
			"[NVMe] ready: nsid {} LBAs {} LBA {} bytes {} MB (admin {} io {})",
			nsid,
			nsze,
			lba_size,
			(lba_size as u64 * nsze) / (1024 * 1024),
			admin.size,
			io_entries
		);
		self.nsid = nsid;
		self.lba_size = lba_size;
		self.nsze = nsze;
		Some(())
	}

	fn fail(&mut self, what: &'static str) {
		if !self.failed {
			serial_println!("[NVMe] {} failed; controller quarantined", what);
		}
		self.failed = true;
	}

	fn flush(&mut self) -> bool {
		if self.failed {
			return false;
		}
		let result = unsafe {
			self.io
				.command(OPCODE_FLUSH, self.nsid, 0, 0, 0, 0, 0)
		};
		if result.is_err() {
			self.fail("flush");
			false
		} else {
			true
		}
	}

	/* Only a timed-out read can resume. A matching success proves the sole
	 * outstanding command finished before the staging page is touched again. */
	fn poll_late_read(&mut self) {
		if !self.late_read {
			return;
		}
		let q = &mut self.io;
		let offset = q.head as usize * 16;
		let ptr = unsafe { q.cq.as_ptr().add(offset) };
		let word = unsafe { read_volatile(ptr.add(12).cast::<u32>()) };
		if (word >> 16) & 1 != q.phase as u32 {
			return;
		}
		fence(Ordering::SeqCst);
		self.late_read = false;
		if word as u16 != q.cid || unsafe { read_volatile(ptr.add(10).cast::<u16>()) } != q.qid {
			return;
		}
		q.advance_completion();
		crate::completed();
		if word >> 17 == 0 {
			self.failed = false;
		}
	}

	fn io_read(&mut self, lba: u64, len: usize) -> bool {
		self.poll_late_read();
		if self.failed {
			return false;
		}
		for attempt in 0..=1 {
			self.io_buf.zero();
			let result = unsafe {
				self.io.command(
					OPCODE_READ,
					self.nsid,
					self.io_buf.phys().as_u64(),
					lba as u32,
					(lba >> 32) as u32,
					0, /* one logical block */
					0,
				)
			};
			match result {
				Ok(()) => return len <= self.io_buf.len(),
				/* Only a matching completion releases the page. Honor Do Not Retry. */
				Err(CommandError::Completed(status)) if attempt == 0 && status & 0x4000 == 0 => {
					serial_println!("[NVMe] retry read lba={} cid={}", lba, self.io.cid);
				}
				Err(CommandError::Timeout) => {
					self.late_read = true;
					break;
				}
				Err(_) => break,
			}
		}
		self.fail("read");
		false
	}

	fn io_write(&mut self, lba: u64) -> bool {
		if self.failed {
			return false;
		}
		let result = unsafe {
			self.io.command(
				OPCODE_WRITE,
				self.nsid,
				self.io_buf.phys().as_u64(),
				lba as u32,
				(lba >> 32) as u32,
				0,
				0,
			)
		};
		if result.is_err() {
			self.fail("write");
			return false;
		}
		self.flush()
	}

	/* read_sector - Read one 512-byte block through the namespace LBA format. */
	pub fn read_sector(&mut self, sector: u64, buf: &mut [u8; 512]) -> bool {
		let lba_size = self.lba_size as u64;
		let total_sectors = self.nsze.saturating_mul(lba_size / 512);
		if sector >= total_sectors {
			return false;
		}
		let byte = sector.saturating_mul(512);
		let lba = byte / lba_size;
		let offset = (byte % lba_size) as usize;
		if !self.io_read(lba, offset + 512) {
			return false;
		}
		let ptr = self.io_buf.as_ptr();
		unsafe {
			core::ptr::copy_nonoverlapping(ptr.add(offset), buf.as_mut_ptr(), 512);
		}
		true
	}

	/* write_sector - Write one 512-byte block, using read-modify-write for 4K LBAs. */
	pub fn write_sector(&mut self, sector: u64, buf: &[u8; 512]) -> bool {
		/* A timed-out command may still DMA from the shared staging page. */
		if self.failed {
			return false;
		}
		let lba_size = self.lba_size as u64;
		let total_sectors = self.nsze.saturating_mul(lba_size / 512);
		if sector >= total_sectors {
			return false;
		}
		let byte = sector.saturating_mul(512);
		let lba = byte / lba_size;
		let offset = (byte % lba_size) as usize;
		if lba_size == 512 {
			unsafe {
				core::ptr::copy_nonoverlapping(buf.as_ptr(), self.io_buf.as_mut_ptr(), 512);
			}
			return self.io_write(lba);
		}
		if !self.io_read(lba, offset + 512) {
			return false;
		}
		unsafe {
			core::ptr::copy_nonoverlapping(
				buf.as_ptr(),
				self.io_buf.as_mut_ptr().add(offset),
				512,
			);
		}
		self.io_write(lba)
	}

	pub fn sector_count(&self) -> u64 {
		self.nsze.saturating_mul((self.lba_size as u64) / 512)
	}

	pub fn namespace(&self) -> u32 {
		self.nsid
	}

	pub fn lba_size(&self) -> u32 {
		self.lba_size
	}

	pub fn is_usable(&self) -> bool {
		!self.failed
	}
}

/* init - Discover and initialize all NVMe controllers in PCI order. */
pub fn init(devices: &[PciDevice]) {
	let mut found = 0usize;
	for dev in devices {
		if !matches!(dev.class(), crate::pci::DeviceClass::Nvme) {
			continue;
		}
		if found >= MAX_NVME {
			serial_println!("[NVMe] controller limit reached");
			break;
		}
		match unsafe { NvmeController::init(*dev) } {
			Some(controller) => {
				CONTROLLERS[found].call_once(|| Mutex::new(controller));
				found += 1;
			}
			None => serial_println!(
				"[NVMe] controller {:02x}:{:02x}.{} init failed or unsupported",
				dev.bus,
				dev.device,
				dev.function
			),
		}
	}
	if SMOKE && found == 2 {
		smoke::run();
	}
	if found > 0 {
		serial_println!("[NVMe] {} controller(s) initialized", found);
	} else {
		serial_println!("[NVMe] no usable controller");
	}
}

/* device_count - Number of contiguous initialized NVMe controller slots. */
pub fn device_count() -> usize {
	let mut count = 0;
	while count < MAX_NVME && CONTROLLERS[count].is_completed() {
		count += 1;
	}
	count
}

/* nvme_at - Access one controller slot. */
pub fn nvme_at(index: usize) -> Option<&'static Mutex<NvmeController>> {
	CONTROLLERS.get(index).and_then(|slot| slot.get())
}
