/*
 * xhci.rs - Generic xHCI controller and USB HID keyboard driver
 *
 * Polled implementation for the portable live ISO. Controller discovery uses
 * the PCI class match; all rings use owned DMA memory. Interrupt transfers
 * deliver boot-protocol keyboard reports into the shared keyboard queue.
 */

use alloc::vec::Vec;
use core::ptr::{read_volatile, write_volatile};
use core::sync::atomic::{Ordering, fence};
use hal::serial_println;
use memory::dma::DmaRegion;
use spin::{Mutex, Once};
use x86_64::structures::paging::PhysFrame;
use x86_64::PhysAddr;

use crate::pci::PciDevice;

const MAX_CONTROLLERS: usize = 4;
const TRB_RING_ENTRIES: usize = 64;
const CMD_RING_ENTRIES: usize = 256;
const EVENT_RING_ENTRIES: usize = 256;

const TRB_NORMAL: u8 = 1;
const TRB_SETUP: u8 = 2;
const TRB_DATA: u8 = 3;
const TRB_STATUS: u8 = 4;
const TRB_LINK: u8 = 6;
const TRB_ENABLE_SLOT: u8 = 9;
const TRB_DISABLE_SLOT: u8 = 10;
const TRB_ADDRESS_DEVICE: u8 = 11;
const TRB_CONFIGURE_ENDPOINT: u8 = 12;
const TRB_EVENT_TRANSFER: u8 = 32;
const TRB_EVENT_COMMAND: u8 = 33;
const TRB_EVENT_PORT_CHANGE: u8 = 34;

const PORT_CCS: u32 = 1 << 0;
const PORT_PED: u32 = 1 << 1;
const PORT_PR: u32 = 1 << 4;
const PORT_PP: u32 = 1 << 9;
const PORT_CHANGE_BITS: u32 = 0x7E_0000;

const COMPLETION_SUCCESS: u8 = 1;
const COMPLETION_SHORT_PACKET: u8 = 13;

/* Controller register offsets. */
const CAP_CAPLENGTH: usize = 0x00;
const CAP_HCSPARAMS1: usize = 0x04;
const CAP_HCSPARAMS2: usize = 0x08;
const CAP_HCCPARAMS1: usize = 0x10;
const CAP_DBOFF: usize = 0x14;
const CAP_RTSOFF: usize = 0x18;

const OP_USBCMD: usize = 0x00;
const OP_USBSTS: usize = 0x04;
const OP_CRCR: usize = 0x18;
const OP_DCBAAP: usize = 0x30;
const OP_CONFIG: usize = 0x38;
const OP_PORTSC: usize = 0x400;

const USBCMD_RS: u32 = 1 << 0;
const USBCMD_HCRST: u32 = 1 << 1;
const USBSTS_HCH: u32 = 1 << 0;
const USBSTS_CNR: u32 = 1 << 11;

const RT_INTERRUPTER0: usize = 0x20;
const IMAN: usize = 0x00;
const ERSTSZ: usize = 0x08;
const ERSTBA: usize = 0x10;
const ERDP: usize = 0x18;

const HCC_64BYTE_CONTEXT: u32 = 1 << 2;

/* ---- small accessors ---- */

unsafe fn rd32(base: *mut u8, offset: usize) -> u32 {
	unsafe { read_volatile(base.add(offset) as *const u32) }
}
unsafe fn wr32(base: *mut u8, offset: usize, value: u32) {
	unsafe { write_volatile(base.add(offset) as *mut u32, value) }
}
unsafe fn rd64(base: *mut u8, offset: usize) -> u64 {
	unsafe { read_volatile(base.add(offset) as *const u64) }
}
unsafe fn wr64(base: *mut u8, offset: usize, value: u64) {
	unsafe { write_volatile(base.add(offset) as *mut u64, value) }
}
unsafe fn rd8(base: *mut u8, offset: usize) -> u8 {
	unsafe { read_volatile(base.add(offset) as *const u8) }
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

/* ---- TRB helpers ---- */

#[derive(Clone, Copy)]
struct Trb {
	param: u64,
	status: u32,
	control: u32,
}

struct TrbRing {
	mem: DmaRegion,
	idx: usize,
	cycle: bool,
	link: usize,
}

impl TrbRing {
	fn new(mut mem: DmaRegion, link: usize) -> Self {
		mem.zero();
		Self {
			mem,
			idx: 0,
			cycle: true,
			link,
		}
	}

	fn phys(&self) -> u64 {
		self.mem.phys().as_u64()
	}

	unsafe fn write_trb(&mut self, index: usize, trb: Trb) {
		let base = self.mem.as_mut_ptr();
		unsafe {
			write_volatile(base.add(index * 16) as *mut u64, trb.param);
			write_volatile(base.add(index * 16 + 8) as *mut u32, trb.status);
			write_volatile(base.add(index * 16 + 12) as *mut u32, trb.control);
		}
	}

	fn advance_link(&mut self) {
		let link = Trb {
			param: self.phys(),
			status: 0,
			control: ((TRB_LINK as u32) << 10) | (1 << 1) | u32::from(self.cycle),
		};
		unsafe { self.write_trb(self.link, link) };
		self.idx = 0;
		self.cycle = !self.cycle;
	}

	fn ensure_space(&mut self, count: usize) {
		if self.idx + count > self.link {
			self.advance_link();
		}
	}

	/* enqueue - Write one or more TRBs with the producer cycle state. */
	fn enqueue(&mut self, trbs: &[Trb]) {
		self.ensure_space(trbs.len());
		for trb in trbs {
			let mut control = trb.control;
			if self.cycle {
				control |= 1;
			} else {
				control &= !1;
			}
			unsafe {
				self.write_trb(self.idx, Trb { control, ..*trb });
			}
			self.idx += 1;
		}
		fence(Ordering::SeqCst);
	}
}

/* ---- controller state ---- */

struct UsbKeyboard {
	slot: u8,
	port: u8,
	speed: u8,
	interface: u8,
	ep_dci: u8,
	max_packet: u16,
	ep0: TrbRing,
	ep_in: TrbRing,
	report: DmaRegion,
	out_ctx: DmaRegion,
	pending: bool,
	prev_keys: [u8; 6],
	prev_mods: u8,
	slot_info: u32,
	slot_info2: u32,
}

struct Scratchpads {
	_array: DmaRegion,
	_buffers: Vec<DmaRegion>,
}

impl Scratchpads {
	fn alloc(count: usize) -> Option<Self> {
		let array_pages = (count * 8).div_ceil(4096).max(1);
		let mut array = DmaRegion::alloc(array_pages)?;
		let mut buffers = Vec::new();
		for index in 0..count {
			let page = DmaRegion::alloc(1)?;
			let phys = page.phys().as_u64();
			unsafe {
				write_volatile(array.as_mut_ptr().add(index * 8) as *mut u64, phys);
			}
			buffers.push(page);
		}
		Some(Self {
			_array: array,
			_buffers: buffers,
		})
	}
}

struct XhciController {
	cap: *mut u8,
	op: *mut u8,
	rt: *mut u8,
	db: *mut u8,
	max_slots: u8,
	max_ports: u8,
	ctx_size: usize,
	cmd: TrbRing,
	event: DmaRegion,
	event_idx: usize,
	event_cycle: bool,
	erdp: *mut u8,
	dcbaa: DmaRegion,
	_scratch: Option<Scratchpads>,
	input: DmaRegion,
	ctrl_buf: DmaRegion,
	device: Option<UsbKeyboard>,
	rescan: bool,
	last_scan: u64,
	scan_counter: u32,
	failed: bool,
}

unsafe impl Send for XhciController {}

static CONTROLLERS: [Once<Mutex<XhciController>>; MAX_CONTROLLERS] =
	[const { Once::new() }; MAX_CONTROLLERS];

impl XhciController {
	unsafe fn init(dev: PciDevice) -> Option<Self> {
		let bar = unsafe { dev.bar_info(0) }?;
		if bar.kind == crate::pci::BarKind::Io || bar.base == 0 {
			return None;
		}
		let first_virt = unsafe { memory::map_mmio_region(bar.base, 4096)? };
		let cap: *mut u8 = first_virt.as_mut_ptr();
		let caplen = unsafe { rd8(cap, CAP_CAPLENGTH) } as u64;
		let hcsparams1 = unsafe { rd32(cap, CAP_HCSPARAMS1) };
		let hcsparams2 = unsafe { rd32(cap, CAP_HCSPARAMS2) };
		let hccparams1 = unsafe { rd32(cap, CAP_HCCPARAMS1) };
		let dboff = unsafe { rd32(cap, CAP_DBOFF) } as u64;
		let rtsoff = unsafe { rd32(cap, CAP_RTSOFF) } as u64;
		let max_slots = (hcsparams1 & 0xFF) as u8;
		let max_ports = ((hcsparams1 >> 24) & 0xFF) as u8;
		let scratch_count = (((hcsparams2 >> 21) & 0x1F) | (((hcsparams2 >> 27) & 0x1F) << 5))
			as usize;
		if max_slots == 0 || max_ports == 0 || caplen < 0x40 {
			return None;
		}
		let needed = [
			caplen + OP_PORTSC as u64 + (max_ports as u64 + 1) * 0x10,
			dboff + 4 * (max_slots as u64 + 1),
			rtsoff + RT_INTERRUPTER0 as u64 + 0x40,
			0x1000,
		]
		.into_iter()
		.max()
		.unwrap_or(0x1000);
		let virt = unsafe { memory::map_mmio_region(bar.base, needed)? };
		let cap: *mut u8 = virt.as_mut_ptr();
		let op = unsafe { cap.add(caplen as usize) };
		let rt = unsafe { cap.add(rtsoff as usize) };
		let db = unsafe { cap.add(dboff as usize) };
		unsafe { dev.enable_bus_master() };

		/* Stop and reset the controller. */
		let cnr_clear = || unsafe { rd32(op, OP_USBSTS) & USBSTS_CNR == 0 };
		if !wait_spin(cnr_clear, 10_000_000) {
			serial_println!("[xHCI] controller not ready (CNR timeout)");
			return None;
		}
		let status = unsafe { rd32(op, OP_USBSTS) };
		if status & 1 == 0 {
			let cmd = unsafe { rd32(op, OP_USBCMD) };
			unsafe { wr32(op, OP_USBCMD, cmd & !USBCMD_RS) };
			if !wait_spin(|| unsafe { rd32(op, OP_USBSTS) & USBSTS_HCH != 0 }, 10_000_000) {
				serial_println!("[xHCI] halt timeout");
				return None;
			}
		}
		unsafe { wr32(op, OP_USBCMD, USBCMD_HCRST) };
		if !wait_spin(
			|| unsafe {
				let cmd = rd32(op, OP_USBCMD);
				let st = rd32(op, OP_USBSTS);
				cmd & USBCMD_HCRST == 0 && st & USBSTS_CNR == 0
			},
			20_000_000,
		) {
			serial_println!("[xHCI] reset timeout");
			return None;
		}

		let cmd_mem = DmaRegion::alloc(1)?;
		let event = DmaRegion::alloc(1)?;
		let erst = DmaRegion::alloc(1)?;
		let dcbaa = DmaRegion::alloc(1)?;
		let input = DmaRegion::alloc(1)?;
		let ctrl_buf = DmaRegion::alloc(1)?;
		let cmd = TrbRing::new(cmd_mem, CMD_RING_ENTRIES - 1);
		let ctx_size = if hccparams1 & HCC_64BYTE_CONTEXT != 0 {
			64
		} else {
			32
		};

		let scratch = if scratch_count > 0 {
			Some(Scratchpads::alloc(scratch_count)?)
		} else {
			None
		};
		if let Some(ref scratch) = scratch {
			unsafe {
				write_volatile(dcbaa.as_ptr() as *mut u64, scratch._array.phys().as_u64());
			}
		}

		unsafe {
			wr32(op, OP_CONFIG, max_slots as u32);
			wr64(op, OP_DCBAAP, dcbaa.phys().as_u64());
			wr64(op, OP_CRCR, cmd.phys() | 1);
		}

		/* Event ring segment table and interrupter 0. */
		let erst_entry = erst.as_ptr() as *mut u64;
		unsafe {
			write_volatile(erst_entry, event.phys().as_u64());
			write_volatile(erst_entry.add(1), EVENT_RING_ENTRIES as u64);
		}
		let interrupter0 = unsafe { rt.add(RT_INTERRUPTER0) };
		let erdp = unsafe { interrupter0.add(ERDP) };
		unsafe {
			wr32(interrupter0, IMAN, 0);
			wr32(interrupter0, ERSTSZ, 1);
			wr64(interrupter0, ERSTBA, erst.phys().as_u64());
			wr64(interrupter0, ERDP, event.phys().as_u64() | 8);
		}

		unsafe { wr32(op, OP_USBCMD, USBCMD_RS) };
		if !wait_spin(|| unsafe { rd32(op, OP_USBSTS) & USBSTS_HCH == 0 }, 10_000_000) {
			serial_println!("[xHCI] start timeout");
			return None;
		}
		serial_println!(
			"[xHCI] ready: slots={} ports={} ctx={} scratch={} bar={:#x}",
			max_slots,
			max_ports,
			ctx_size,
			scratch_count,
			bar.base
		);
		Some(Self {
			cap,
			op,
			rt: interrupter0,
			db,
			max_slots,
			max_ports,
			ctx_size,
			cmd,
			event,
			event_idx: 0,
			event_cycle: true,
			erdp,
			dcbaa,
			_scratch: scratch,
			input,
			ctrl_buf,
			device: None,
			rescan: true,
			last_scan: 0,
			scan_counter: 0,
			failed: false,
		})
	}

	unsafe fn port_sc(&self, port: u8) -> u32 {
		unsafe { rd32(self.op, OP_PORTSC + (port as usize - 1) * 0x10) }
	}

	unsafe fn write_port_sc(&self, port: u8, value: u32) {
		unsafe { wr32(self.op, OP_PORTSC + (port as usize - 1) * 0x10, value) }
	}

	unsafe fn next_event(&mut self) -> Option<Trb> {
		let base = self.event.as_ptr();
		let offset = self.event_idx * 16;
		let trb = unsafe {
			Trb {
				param: read_volatile(base.add(offset) as *const u64),
				status: read_volatile(base.add(offset + 8) as *const u32),
				control: read_volatile(base.add(offset + 12) as *const u32),
			}
		};
		if ((trb.control & 1) != 0) != self.event_cycle {
			return None;
		}
		self.event_idx += 1;
		if self.event_idx == EVENT_RING_ENTRIES {
			self.event_idx = 0;
			self.event_cycle = !self.event_cycle;
		}
		let dequeue = self.event.phys().as_u64() + (self.event_idx as u64) * 16;
		unsafe { write_volatile(self.erdp as *mut u64, dequeue | 8) };
		fence(Ordering::SeqCst);
		Some(trb)
	}

	fn submit_command(&mut self, slot: u8, ty: u8, param: u64) -> Result<(u8, u8), &'static str> {
		let trb = Trb {
			param,
			status: 0,
			control: ((ty as u32) << 10) | ((slot as u32) << 24),
		};
		self.cmd.enqueue(&[trb]);
		unsafe { wr32(self.db, 0, 0) };
		let mut spins = 0usize;
		while spins < 40_000_000 {
			if let Some(event) = unsafe { self.next_event() } {
				let event_type = ((event.control >> 10) & 0x3F) as u8;
				match event_type {
					TRB_EVENT_COMMAND => {
						let code = ((event.status >> 24) & 0xFF) as u8;
						let result_slot = ((event.control >> 24) & 0xFF) as u8;
						if code == COMPLETION_SUCCESS {
							return Ok((code, result_slot));
						}
						serial_println!(
							"[xHCI] command {} failed code {} slot {}",
							ty,
							code,
							result_slot
						);
						return Err("command failed");
					}
					TRB_EVENT_PORT_CHANGE => self.rescan = true,
					_ => {}
				}
			}
			spins += 1;
			core::hint::spin_loop();
		}
		Err("command timeout")
	}

	fn wait_transfer(
		&mut self,
		slot: u8,
		dci: u8,
		spins_limit: usize,
	) -> Result<(usize, u8), &'static str> {
		let mut spins = 0usize;
		while spins < spins_limit {
			if let Some(event) = unsafe { self.next_event() } {
				let event_type = ((event.control >> 10) & 0x3F) as u8;
				match event_type {
					TRB_EVENT_TRANSFER => {
						let event_slot = ((event.control >> 24) & 0xFF) as u8;
						let event_dci = ((event.control >> 16) & 0x1F) as u8;
						if event_slot == slot && event_dci == dci {
							let code = ((event.status >> 24) & 0xFF) as u8;
							let residual = (event.status & 0x00FF_FFFF) as usize;
							if code == COMPLETION_SUCCESS || code == COMPLETION_SHORT_PACKET {
								return Ok((residual, code));
							}
							serial_println!(
								"[xHCI] transfer slot {} ep {} failed code {}",
								slot,
								dci,
								code
							);
							return Err("transfer failed");
						}
					}
					TRB_EVENT_PORT_CHANGE => self.rescan = true,
					_ => {}
				}
			}
			spins += 1;
			core::hint::spin_loop();
		}
		Err("transfer timeout")
	}

	#[allow(clippy::too_many_arguments)]
	fn control_transfer(
		&mut self,
		slot: u8,
		ep0: &mut TrbRing,
		setup: [u8; 8],
		out: Option<&[u8]>,
		input_len: usize,
	) -> Result<usize, &'static str> {
		let data_len = out.map(|d| d.len()).unwrap_or(input_len);
		if data_len > self.ctrl_buf.len() {
			return Err("control data too large");
		}
		let is_in = setup[0] & 0x80 != 0;
		if let Some(data) = out {
			unsafe {
				core::ptr::copy_nonoverlapping(
					data.as_ptr(),
					self.ctrl_buf.as_mut_ptr(),
					data.len(),
				);
			}
		}
		let setup_param = u64::from_le_bytes(setup);
		let trt = if data_len == 0 {
			0u32
		} else if is_in {
			3u32
		} else {
			2u32
		};
		let setup_trb = Trb {
			param: setup_param,
			status: 8,
			control: ((TRB_SETUP as u32) << 10) | (1 << 6) | (trt << 16),
		};
		let mut trbs = [Trb {
			param: 0,
			status: 0,
			control: 0,
		}; 3];
		let mut count = 1;
		trbs[0] = setup_trb;
		if data_len > 0 {
			trbs[count] = Trb {
				param: self.ctrl_buf.phys().as_u64(),
				status: data_len as u32,
				control: ((TRB_DATA as u32) << 10) | if is_in { 1 << 16 } else { 0 },
			};
			count += 1;
		}
		let status_dir = if data_len > 0 && !is_in { 1u32 << 16 } else { 0 };
		trbs[count] = Trb {
			param: 0,
			status: 0,
			control: ((TRB_STATUS as u32) << 10) | (1 << 5) | status_dir,
		};
		count += 1;
		ep0.enqueue(&trbs[..count]);
		unsafe { wr32(self.db, slot as usize * 4, 1) };
		let (residual, _) = self.wait_transfer(slot, 1, 40_000_000)?;
		let actual = data_len.saturating_sub(residual.min(data_len));
		Ok(actual)
	}

	fn clear_input(&mut self) {
		self.input.zero();
	}

	fn put_input_ctx(&mut self, dci: usize, words: &[u32]) {
		let offset = 32 + dci * self.ctx_size;
		let base = unsafe { self.input.as_mut_ptr().add(offset) } as *mut u32;
		for (index, word) in words.iter().enumerate() {
			if index * 4 < self.ctx_size {
				unsafe { write_volatile(base.add(index), *word) };
			}
		}
	}

	fn set_dcbaa(&mut self, slot: u8, phys: u64) {
		let entries = self.dcbaa.as_mut_ptr() as *mut u64;
		unsafe { write_volatile(entries.add(slot as usize), phys) };
	}

	unsafe fn reset_port(&mut self, port: u8) -> Option<u8> {
		let mut value = unsafe { self.port_sc(port) };
		if value & PORT_CCS == 0 {
			return None;
		}
		if value & PORT_PP == 0 {
			value |= PORT_PP;
			unsafe { self.write_port_sc(port, value) };
			value = unsafe { self.port_sc(port) };
		}
		/* Clear change bits and PED, then start a port reset. */
		let write = (value & !PORT_CHANGE_BITS & !PORT_PED) | PORT_PR | PORT_PP;
		unsafe { self.write_port_sc(port, write) };
		let mut ok = false;
		let mut final_value = 0;
		for _ in 0..20_000_000 {
			final_value = unsafe { self.port_sc(port) };
			if final_value & PORT_PR == 0 {
				ok = final_value & PORT_PED != 0;
				break;
			}
			core::hint::spin_loop();
		}
		if !ok {
			serial_println!("[xHCI] port {} reset failed status={:#x}", port, final_value);
			return None;
		}
		let speed = ((final_value >> 10) & 0xF) as u8;
		Some(speed)
	}

	fn get_descriptor(
		&mut self,
		slot: u8,
		ep0: &mut TrbRing,
		desc_type: u8,
		index: u8,
		length: usize,
		buffer: &mut [u8],
	) -> Result<usize, &'static str> {
		let setup = [
			0x80,
			0x06,
			0x00,
			desc_type,
			index,
			0,
			(length & 0xFF) as u8,
			((length >> 8) & 0xFF) as u8,
		];
		let request_len = length.min(buffer.len());
		let actual = self.control_transfer(slot, ep0, setup, None, request_len)?;
		unsafe {
			core::ptr::copy_nonoverlapping(
				self.ctrl_buf.as_ptr(),
				buffer.as_mut_ptr(),
				actual.min(request_len),
			);
		}
		Ok(actual.min(request_len))
	}

	fn send_class_no_data(
		&mut self,
		slot: u8,
		ep0: &mut TrbRing,
		request_type: u8,
		request: u8,
		value: u16,
		index: u16,
	) -> Result<(), &'static str> {
		let setup = [
			request_type,
			request,
			(value & 0xFF) as u8,
			(value >> 8) as u8,
			(index & 0xFF) as u8,
			(index >> 8) as u8,
			0,
			0,
		];
		self.control_transfer(slot, ep0, setup, None, 0)?;
		Ok(())
	}

	unsafe fn enumerate_port(&mut self, port: u8, speed: u8) -> Option<UsbKeyboard> {
		let ep0_mem = DmaRegion::alloc(1)?;
		let mut ep0 = TrbRing::new(ep0_mem, TRB_RING_ENTRIES - 1);
		let out_ctx = DmaRegion::alloc(1)?;
		let report = DmaRegion::alloc(1)?;
		let ep_mem = DmaRegion::alloc(1)?;
		let ep_in = TrbRing::new(ep_mem, TRB_RING_ENTRIES - 1);

		let (_, slot) = self.submit_command(0, TRB_ENABLE_SLOT, 0).ok()?;
		if slot == 0 || slot > self.max_slots {
			serial_println!("[xHCI] invalid slot {}", slot);
			return None;
		}
		let out_phys = out_ctx.phys().as_u64();
		self.set_dcbaa(slot, out_phys);

		let ep0_max: u32 = match speed {
			4 => 512,
			3 => 64,
			_ => 8,
		};
		self.clear_input();
		let icc = self.input.as_mut_ptr() as *mut u32;
		unsafe {
			write_volatile(icc.add(0), 0);
			write_volatile(icc.add(1), 0b11); /* slot + EP0 */
		}
		let slot_info = ((speed as u32) << 20) | (1u32 << 27);
		let slot_info2 = (port as u32) << 16;
		self.put_input_ctx(0, &[slot_info, slot_info2, 0, 0]);
		let ep0_ctx = [
			(4u32 << 3) | (3u32 << 1) | (ep0_max << 16),
			0,
			(ep0.phys() as u32) | 1,
			(ep0.phys() >> 32) as u32,
			8,
			0,
			0,
			0,
		];
		self.put_input_ctx(1, &ep0_ctx);
		let input_phys = self.input.phys().as_u64();
		self.submit_command(slot, TRB_ADDRESS_DEVICE, input_phys).ok()?;
		serial_println!("[xHCI] port {} slot {} speed {} addressed", port, slot, speed);

		/* Read the device descriptor. */
		let mut device_desc = [0u8; 18];
		let got = self
			.get_descriptor(slot, &mut ep0, 1, 0, 18, &mut device_desc)
			.ok()?;
		if got < 18 || device_desc[1] != 1 {
			serial_println!("[xHCI] bad device descriptor ({} bytes)", got);
			return None;
		}
		let class = device_desc[4];
		let _ = class;

		/* Read the configuration descriptor header, then the whole set. */
		let mut config_head = [0u8; 9];
		let got = self
			.get_descriptor(slot, &mut ep0, 2, 0, 9, &mut config_head)
			.ok()?;
		if got < 9 || config_head[1] != 2 {
			serial_println!("[xHCI] bad config header ({} bytes)", got);
			return None;
		}
		let total_len = u16::from_le_bytes([config_head[2], config_head[3]]) as usize;
		if !(9..=512).contains(&total_len) {
			serial_println!("[xHCI] invalid config length {}", total_len);
			return None;
		}
		let mut config = [0u8; 512];
		let got = self
			.get_descriptor(slot, &mut ep0, 2, 0, total_len, &mut config)
			.ok()?;
		if got < total_len {
			serial_println!("[xHCI] short config descriptor {}/{}", got, total_len);
			return None;
		}
		let config_value = config[5];
		let mut interface = None;
		let mut ep_addr = 0u8;
		let mut max_packet = 0u16;
		let mut interval = 0u8;
		let mut offset = 0usize;
		let mut current_interface: Option<(u8, u8, u8)> = None;
		while offset + 2 <= total_len {
			let len = config[offset] as usize;
			let ty = config[offset + 1];
			if len < 2 || offset + len > total_len {
				break;
			}
			if ty == 4 && len >= 9 {
				let iface = config[offset + 2];
				let alt = config[offset + 3];
				let iface_class = config[offset + 5];
				let iface_sub = config[offset + 6];
				let iface_proto = config[offset + 7];
				if current_interface.is_none()
					&& alt == 0
					&& iface_class == 3
					&& iface_sub == 1
					&& iface_proto == 1
				{
					current_interface = Some((iface, iface_class, iface_proto));
				} else if current_interface.is_some()
					&& current_interface.map(|(i, _, _)| i) != Some(iface)
				{
					current_interface = None;
				}
			} else if ty == 5
				&& len >= 7
				&& current_interface.is_some()
				&& interface.is_none()
			{
				let address = config[offset + 2];
				let attributes = config[offset + 3] & 0x3;
				if address & 0x80 != 0 && attributes == 3 {
					ep_addr = address;
					max_packet = u16::from_le_bytes([config[offset + 4], config[offset + 5]])
						& 0x7FF;
					interval = config[offset + 6];
					interface = current_interface.map(|(i, _, _)| i);
				}
			}
			offset += len;
		}
		let Some(interface) = interface else {
			serial_println!("[xHCI] no HID boot keyboard interface found");
			return None;
		};
		if ep_addr == 0 || max_packet == 0 {
			serial_println!("[xHCI] invalid keyboard endpoint");
			return None;
		}
		self.send_class_no_data(slot, &mut ep0, 0x00, 0x09, config_value as u16, 0)
			.ok()?;
		let _ = self.send_class_no_data(slot, &mut ep0, 0x21, 0x0B, 0, interface as u16);
		let ep_number = ep_addr & 0x0F;
		let ep_dci = (ep_number * 2 + 1) as u8;
		self.clear_input();
		let icc = self.input.as_mut_ptr() as *mut u32;
		unsafe {
			write_volatile(icc.add(0), 0);
			write_volatile(icc.add(1), 1 | (1u32 << ep_dci));
		}
		let configure_slot_info = ((speed as u32) << 20) | ((ep_dci as u32) << 27);
		self.put_input_ctx(
			0,
			&[configure_slot_info, slot_info2, 0, 0, 0, 0, 0, 0],
		);
		let ep_ctx = [
			((interval.max(1) as u32) << 16),
			(7u32 << 3) | (3u32 << 1) | ((max_packet as u32) << 16),
			(ep_in.phys() as u32) | 1,
			(ep_in.phys() >> 32) as u32,
			max_packet as u32,
			0,
			0,
			0,
		];
		self.put_input_ctx(ep_dci as usize, &ep_ctx);
		self.submit_command(slot, TRB_CONFIGURE_ENDPOINT, input_phys)
			.ok()?;
		serial_println!(
			"[xHCI] HID keyboard ready: slot {} iface {} ep {:#x} maxpkt {} interval {}",
			slot,
			interface,
			ep_addr,
			max_packet,
			interval
		);
		Some(UsbKeyboard {
			slot,
			port,
			speed,
			interface,
			ep_dci,
			max_packet,
			ep0,
			ep_in,
			report,
			out_ctx,
			pending: false,
			prev_keys: [0; 6],
			prev_mods: 0,
			slot_info,
			slot_info2,
		})
	}

	fn arm_keyboard(&mut self) {
		let Some(device) = self.device.as_mut() else {
			return;
		};
		if device.pending {
			return;
		}
		let trb = Trb {
			param: device.report.phys().as_u64(),
			status: device.max_packet as u32,
			control: ((TRB_NORMAL as u32) << 10) | (1 << 5),
		};
		device.ep_in.enqueue(&[trb]);
		device.pending = true;
		unsafe {
			wr32(self.db, device.slot as usize * 4, device.ep_dci as u32);
		}
	}

	fn translate_report(&mut self) {
		let Some(device) = self.device.as_mut() else {
			return;
		};
		let report = unsafe {
			core::slice::from_raw_parts(device.report.as_ptr(), device.max_packet as usize)
		};
		if report.len() < 3 {
			return;
		}
		let mods = report[0];
		let shift = mods & 0x22 != 0;
		let mut keys = [0u8; 6];
		let key_count = (report.len() - 2).min(6);
		keys[..key_count].copy_from_slice(&report[2..2 + key_count]);
		let old = device.prev_keys;
		let old_mods = device.prev_mods;
		device.prev_keys = keys;
		device.prev_mods = mods;
		let _ = old_mods;
		for &key in keys.iter() {
			if key == 0 || old.contains(&key) {
				continue;
			}
			if let Some(ascii) = hid_usage_to_ascii(key, shift) {
				keyboard::inject_key(ascii);
			}
		}
	}

	fn remove_device(&mut self, reason: &str) {
		if let Some(device) = self.device.take() {
			serial_println!("[xHCI] keyboard removed: {} (slot {})", reason, device.slot);
			let slot = device.slot;
			let _ = self.submit_command(slot, TRB_DISABLE_SLOT, 0);
			self.set_dcbaa(slot, 0);
		}
	}

	fn scan_ports(&mut self) {
		if self.failed {
			return;
		}
		let current_port = self.device.as_ref().map(|d| d.port);
		if let Some(port) = current_port {
			let status = unsafe { self.port_sc(port) };
			if status & PORT_CCS == 0 {
				self.remove_device("disconnected");
			}
		}
		if self.device.is_none() {
			for port in 1..=self.max_ports {
				let status = unsafe { self.port_sc(port) };
				if status & PORT_PP == 0 {
					unsafe { self.write_port_sc(port, status | PORT_PP) };
				}
				let status = unsafe { self.port_sc(port) };
				if status & PORT_CCS == 0 {
					continue;
				}
				let Some(speed) = (unsafe { self.reset_port(port) }) else {
					continue;
				};
				match unsafe { self.enumerate_port(port, speed) } {
					Some(device) => {
						self.device = Some(device);
						self.arm_keyboard();
						break;
					}
					None => {
						serial_println!("[xHCI] port {} enumeration failed", port);
					}
				}
			}
		}
		self.arm_keyboard();
	}

	fn poll(&mut self) {
		if self.failed {
			return;
		}
		/* Drain up to a bounded number of events per poll. */
		for _ in 0..64 {
			let Some(event) = (unsafe { self.next_event() }) else {
				break;
			};
			let event_type = ((event.control >> 10) & 0x3F) as u8;
			if event_type == TRB_EVENT_PORT_CHANGE {
				self.rescan = true;
				continue;
			}
			if event_type != TRB_EVENT_TRANSFER {
				continue;
			}
			let event_slot = ((event.control >> 24) & 0xFF) as u8;
			let event_dci = ((event.control >> 16) & 0x1F) as u8;
			let code = ((event.status >> 24) & 0xFF) as u8;
			let matches = self.device.as_ref().is_some_and(|d| {
				d.slot == event_slot && d.ep_dci == event_dci && d.pending
			});
			if !matches {
				continue;
			}
			if code != COMPLETION_SUCCESS && code != COMPLETION_SHORT_PACKET {
				self.remove_device("transfer error");
				self.rescan = true;
				continue;
			}
						if let Some(device) = self.device.as_mut() {
				device.pending = false;
			}
			self.translate_report();
			self.arm_keyboard();
			if let Some(device) = self.device.as_mut() {
				device.report.zero();
			}
		}

		let now = apic::timer::ticks();
		let scan_due = if self.rescan {
			true
		} else if now != 0 {
			if self.last_scan == 0 || now.wrapping_sub(self.last_scan) >= 64 {
				self.last_scan = now;
				true
			} else {
				false
			}
		} else {
			self.scan_counter = self.scan_counter.wrapping_add(1);
			if self.scan_counter >= 5000 {
				self.scan_counter = 0;
				true
			} else {
				false
			}
		};
		if scan_due {
			self.rescan = false;
			self.scan_ports();
		}
	}
}

/* hid_usage_to_ascii - Translate HID keyboard usage IDs (page 0x07). */
fn hid_usage_to_ascii(usage: u8, shift: bool) -> Option<u8> {
	let normal = match usage {
		0x04..=0x1D => b'a' + (usage - 0x04),
		0x1E..=0x26 => b'1' + (usage - 0x1E),
		0x27 => b'0',
		0x28 => b'\n',
		0x29 => 0x1B,
		0x2A => 0x08,
		0x2B => b'\t',
		0x2C => b' ',
		0x2D => b'-',
		0x2E => b'=',
		0x2F => b'[',
		0x30 => b']',
		0x31 => b'\\',
		0x33 => b';',
		0x34 => b'\'',
		0x35 => b'`',
		0x36 => b',',
		0x37 => b'.',
		0x38 => b'/',
		_ => return None,
	};
	if !shift {
		return Some(normal);
	}
	let shifted = match usage {
		0x04..=0x1D => normal - 32,
		0x1E..=0x26 => b"!@#$%^&*("[((usage - 0x1E) as usize)] ,
		0x27 => b')',
		0x28..=0x2C => normal,
		0x2D => b'_',
		0x2E => b'+',
		0x2F => b'{',
		0x30 => b'}',
		0x31 => b'|',
		0x33 => b':',
		0x34 => b'"',
		0x35 => b'~',
		0x36 => b'<',
		0x37 => b'>',
		0x38 => b'?',
		_ => return None,
	};
	Some(shifted)
}

/* init - Discover and initialize xHCI controllers from the PCI device list. */
pub fn init(devices: &[PciDevice]) {
	let mut found = 0usize;
	for dev in devices {
		if !matches!(dev.class(), crate::pci::DeviceClass::Xhci) {
			continue;
		}
		if found >= MAX_CONTROLLERS {
			serial_println!("[xHCI] controller limit reached; skipping extra controller");
			break;
		}
		match unsafe { XhciController::init(*dev) } {
			Some(mut controller) => {
				controller.scan_ports();
				CONTROLLERS[found].call_once(|| Mutex::new(controller));
				found += 1;
			}
			None => serial_println!(
				"[xHCI] controller {:02x}:{:02x}.{} init failed",
				dev.bus,
				dev.device,
				dev.function
			),
		}
	}
	if found > 0 {
		serial_println!("[xHCI] {} controller(s) initialized; polled input active", found);
		keyboard::set_poll_hook(poll_input);
	} else {
		serial_println!("[xHCI] no usable xHCI controller");
	}
}

/* poll_input - Called from pop_key when no PS/2 or queued input is ready. */
pub fn poll_input() {
	for slot in CONTROLLERS.iter() {
		if let Some(controller) = slot.get() {
			if let Some(mut guard) = controller.try_lock() {
				guard.poll();
			}
		}
	}
}
