/*
 * Directly attached USB boot keyboards. xHCI 1.2b section 4.3/4.6,
 * USB 2.0 chapter 9 and HID 1.11 Appendix B.
 */

use super::*;

const PORT_CHANGES: u32 = 0x00fe_0000;
const PORT_RESET: u32 = 1 << 4;
const PORT_ENABLED: u32 = 1 << 1;
const PORT_CONNECTED: u32 = 1;
const EVENT_TRANSFER: u32 = 32;
const ENABLE_SLOT: u32 = 9;
const DISABLE_SLOT: u32 = 10;
const ADDRESS_DEVICE: u32 = 11;
const CONFIGURE_ENDPOINT: u32 = 12;
const EVALUATE_CONTEXT: u32 = 13;
const TRB_IOC: u32 = 1 << 5;
const TRB_IDT: u32 = 1 << 6;
const TRB_ISP: u32 = 1 << 2;
const MAX_CONFIG: usize = PAGE_SIZE;

struct KeyboardEndpoint {
	dci: u8,
	ring: Ring,
	report: DmaPage,
	state: keyboard::usb::BootKeyboard,
	pending: u64,
	packet_size: u16,
}

pub(super) struct Device {
	pub(super) port: u8,
	pub(super) slot: u8,
	input: DmaPage,
	output: DmaPage,
	control: Ring,
	buffer: DmaPage,
	keyboard: Option<KeyboardEndpoint>,
}

impl Device {
	fn new(regs: Registers, port: u8) -> Result<Self, &'static str> {
		Ok(Self {
			port,
			slot: 0,
			input: DmaPage::new(regs.address64)?,
			output: DmaPage::new(regs.address64)?,
			control: Ring::new(regs.address64)?,
			buffer: DmaPage::new(regs.address64)?,
			keyboard: None,
		})
	}

	fn prepare_input(&self, regs: Registers, add: u32) {
		unsafe { core::ptr::write_bytes(self.input.virt as *mut u8, 0, PAGE_SIZE) };
		self.input.write32(4, add);
		/* Copy controller-owned slot and EP0 contexts before modifying them. */
		for offset in (0..2 * regs.context_size).step_by(4) {
			self.input
				.write32(regs.context_size + offset, self.output.read32(offset));
		}
	}

	fn doorbell(&self, regs: Registers, dci: u8) {
		fence(Ordering::SeqCst);
		regs.write(regs.doorbell + self.slot as usize * 4, dci as u32);
	}

	fn read_buffer(&self, index: usize) -> u8 {
		debug_assert!(index < PAGE_SIZE);
		unsafe { read_volatile((self.buffer.virt + index as u64) as *const u8) }
	}

	fn keyboard_transfer(&mut self, regs: Registers) {
		let Some(keyboard) = &mut self.keyboard else {
			return;
		};
		let dci = keyboard.dci;
		keyboard.pending = keyboard.ring.push(Trb {
			parameter: keyboard.report.phys,
			status: keyboard.packet_size as u32,
			control: (1 << 10) | TRB_IOC | TRB_ISP,
		});
		self.doorbell(regs, dci);
	}

	pub(super) fn handle_event(&mut self, regs: Registers, event: Trb) {
		let Some(keyboard) = &mut self.keyboard else {
			return;
		};
		if ((event.control >> 16) & 0x1f) as u8 != keyboard.dci
			|| event.parameter != keyboard.pending
		{
			return;
		}
		let transferred = (keyboard.packet_size as u32).saturating_sub(event.status & 0x00ff_ffff);
		if matches!(event.completion(), 1 | 13) && transferred >= 8 {
			let mut report = [0; 8];
			for (index, byte) in report.iter_mut().enumerate() {
				*byte =
					unsafe { read_volatile((keyboard.report.virt + index as u64) as *const u8) };
			}
			keyboard.state.report(report);
		} else if !matches!(event.completion(), 1 | 13) {
			hal::serial_println!(
				"[xHCI] keyboard transfer failed: slot={} code={}",
				self.slot,
				event.completion()
			);
			/* Halted/failed endpoints are retired on disconnect. */
			return;
		}
		self.keyboard_transfer(regs);
	}
}

#[derive(Clone, Copy)]
struct KeyboardConfig {
	configuration: u8,
	interface: u8,
	endpoint: u8,
	packet_size: u16,
	interval: u8,
}

fn parse_keyboard(device: &Device, length: usize) -> Option<KeyboardConfig> {
	let configuration = device.read_buffer(5);
	if configuration == 0 {
		return None;
	}
	let mut interface = None;
	let mut offset = 0;
	while offset + 2 <= length {
		let size = device.read_buffer(offset) as usize;
		let kind = device.read_buffer(offset + 1);
		if size < 2 || offset + size > length {
			return None;
		}
		if kind == 4 {
			interface = if size >= 9
				&& device.read_buffer(offset + 3) == 0
				&& device.read_buffer(offset + 5) == 3
				&& device.read_buffer(offset + 6) == 1
				&& device.read_buffer(offset + 7) == 1
			{
				Some(device.read_buffer(offset + 2))
			} else {
				None
			};
		}
		if kind == 5 && size >= 7 {
			if let Some(interface) = interface {
				let address = device.read_buffer(offset + 2);
				let attributes = device.read_buffer(offset + 3);
				let packet = u16::from_le_bytes([
					device.read_buffer(offset + 4),
					device.read_buffer(offset + 5),
				]);
				let interval = device.read_buffer(offset + 6);
				if address & 0x80 != 0
					&& address & 0x0f != 0
					&& attributes & 3 == 3
					&& (8..=1024).contains(&packet)
					&& interval != 0
				{
					return Some(KeyboardConfig {
						configuration,
						interface,
						endpoint: address & 0x0f,
						packet_size: packet,
						interval,
					});
				}
			}
		}
		offset += size;
	}
	None
}

impl Controller {
	/* xHCI Supported Protocol capability identifies each root port's slot type. */
	fn port_protocol(&self, port: u8) -> (u32, u8) {
		let mut offset = self.regs.ext;
		for _ in 0..256 {
			if offset == 0 || offset + 4 > self.regs.size {
				break;
			}
			let header = self.regs.read(offset);
			if header & 0xff == 2 && offset + 16 <= self.regs.size {
				let ports = self.regs.read(offset + 8);
				let first = (ports & 0xff) as u8;
				let count = ((ports >> 8) & 0xff) as u8;
				if port >= first && (port - first) < count {
					return (self.regs.read(offset + 12) & 0x1f, (header >> 24) as u8);
				}
			}
			let next = ((header >> 8) & 0xff) as usize * 4;
			if next == 0 {
				break;
			}
			offset += next;
		}
		(0, 0)
	}

	fn port_status(&self, port: u8) -> u32 {
		self.regs.read(self.regs.port(port))
	}

	/* USB2 root ports require reset before enabling a device slot. */
	fn reset_port(&self, port: u8) -> Result<u8, &'static str> {
		delay_ms(100);
		let status = self.port_status(port);
		if status & PORT_CONNECTED == 0 {
			return Err("port disconnected");
		}
		self.regs.port_write(port, status & PORT_CHANGES);
		if self.port_protocol(port).1 >= 3 || (status >> 10) & 0xf > 3 {
			return Err("unsupported SuperSpeed port");
		}
		// Reset even an already-enabled USB2 port: firmware may have assigned an address.
		self.regs.port_write(port, PORT_RESET);
		if !wait_for(|| {
			let status = self.port_status(port);
			status & PORT_RESET == 0 && status & PORT_ENABLED != 0
		}) {
			return Err("port reset timeout");
		}
		delay_ms(10);
		let status = self.port_status(port);
		if status & (PORT_CONNECTED | PORT_ENABLED) != (PORT_CONNECTED | PORT_ENABLED) {
			return Err("port disconnected during reset");
		}
		self.regs.port_write(port, status & PORT_CHANGES);
		let speed = ((status >> 10) & 0xf) as u8;
		if !(1..=3).contains(&speed) {
			return Err("unsupported USB speed");
		}
		Ok(speed)
	}

	fn device_command(&mut self, device: &Device, kind: u32) -> Result<(), &'static str> {
		self.command(Trb {
			parameter: device.input.phys,
			status: 0,
			control: (kind << 10) | ((device.slot as u32) << 24),
		})
		.map(|_| ())
	}

	/* Execute a control TD, waiting for its status stage before reusing DMA. */
	fn control(&mut self, device: &mut Device, setup: [u8; 8]) -> Result<usize, &'static str> {
		let length = u16::from_le_bytes([setup[6], setup[7]]) as usize;
		if length > MAX_CONFIG || (length != 0 && setup[0] & 0x80 == 0) {
			return Err("unsupported control request");
		}
		unsafe { core::ptr::write_bytes(device.buffer.virt as *mut u8, 0, PAGE_SIZE) };
		let setup_trb = device.control.push(Trb {
			parameter: u64::from_le_bytes(setup),
			status: 8,
			control: (2 << 10) | TRB_IDT | if length != 0 { 3 << 16 } else { 0 },
		});
		let data_trb = if length != 0 {
			Some(device.control.push(Trb {
				parameter: device.buffer.phys,
				status: length as u32,
				control: (3 << 10) | (1 << 16) | TRB_ISP,
			}))
		} else {
			None
		};
		let status_trb = device.control.push(Trb {
			parameter: 0,
			status: 0,
			control: (4 << 10) | TRB_IOC | if length == 0 { 1 << 16 } else { 0 },
		});
		device.doorbell(self.regs, 1);
		let mut result = Err("control transfer timeout");
		let mut received = length;
		wait_for(|| {
			while let Some(event) = self.event() {
				if event.kind() != EVENT_TRANSFER
					|| (event.control >> 24) as u8 != device.slot
					|| (event.control >> 16) & 0x1f != 1
				{
					self.handle_event(event);
					continue;
				}
				if event.completion() == 13 && Some(event.parameter) == data_trb {
					received = length.saturating_sub((event.status & 0x00ff_ffff) as usize);
					continue;
				}
				if event.parameter == status_trb && event.completion() == 1 {
					result = Ok(received);
					return true;
				}
				if event.parameter == setup_trb
					|| Some(event.parameter) == data_trb
					|| event.parameter == status_trb
				{
					hal::serial_println!(
						"[xHCI] control transfer failed: slot={} code={}",
						device.slot,
						event.completion()
					);
					result = Err("control transfer failed");
					return true;
				}
			}
			self.regs.read(self.regs.op + 4) & STS_ERROR != 0
		});
		result
	}

	fn get_descriptor(
		&mut self,
		device: &mut Device,
		kind: u8,
		index: u8,
		length: usize,
	) -> Result<usize, &'static str> {
		let len = (length as u16).to_le_bytes();
		self.control(device, [0x80, 6, index, kind, 0, 0, len[0], len[1]])
	}

	fn address_device(&mut self, device: &mut Device, speed: u8) -> Result<(), &'static str> {
		let regs = self.regs;
		let slot = (self
			.command(Trb {
				parameter: 0,
				status: 0,
				control: (ENABLE_SLOT << 10) | (self.port_protocol(device.port).0 << 16),
			})?
			.control
			>> 24) as u8;
		if slot == 0 || slot > regs.slots {
			return Err("invalid enabled slot");
		}
		device.slot = slot;
		self.dcbaa.write64(slot as usize * 8, device.output.phys);
		let context = regs.context_size;
		device.input.write32(4, 3);
		device
			.input
			.write32(context, ((speed as u32) << 20) | (1 << 27));
		device
			.input
			.write32(context + 4, (device.port as u32) << 16);
		let ep0 = context * 2;
		let packet = if speed == 3 { 64 } else { 8 };
		device
			.input
			.write32(ep0 + 4, (packet << 16) | (4 << 3) | (3 << 1));
		device.input.write64(ep0 + 8, device.control.page.phys | 1);
		device.input.write32(ep0 + 16, 8);
		self.device_command(device, ADDRESS_DEVICE)?;

		if self.get_descriptor(device, 1, 0, 8)? < 8 || device.read_buffer(1) != 1 {
			return Err("invalid device descriptor");
		}
		let max_packet = device.read_buffer(7) as u32;
		if !matches!(max_packet, 8 | 16 | 32 | 64) {
			return Err("invalid EP0 packet size");
		}
		if max_packet != packet {
			device.prepare_input(regs, 2);
			let value = device.input.read32(ep0 + 4);
			device
				.input
				.write32(ep0 + 4, (value & 0xffff) | (max_packet << 16));
			self.device_command(device, EVALUATE_CONTEXT)?;
		}
		Ok(())
	}

	fn configure_keyboard(&mut self, device: &mut Device, speed: u8) -> Result<(), &'static str> {
		if self.get_descriptor(device, 1, 0, 18)? < 18 {
			return Err("short device descriptor");
		}
		let configs = device.read_buffer(17);
		let mut found = None;
		for index in 0..configs.min(8) {
			if self.get_descriptor(device, 2, index, 9)? < 9 || device.read_buffer(1) != 2 {
				return Err("invalid configuration descriptor");
			}
			let length =
				u16::from_le_bytes([device.read_buffer(2), device.read_buffer(3)]) as usize;
			if !(9..=MAX_CONFIG).contains(&length) {
				return Err("unsupported configuration length");
			}
			if self.get_descriptor(device, 2, index, length)? != length {
				return Err("short configuration descriptor");
			}
			if let Some(config) = parse_keyboard(device, length) {
				found = Some(config);
				break;
			}
		}
		let config = found.ok_or("no boot keyboard interface")?;
		let max_packet = match speed {
			2 => 8,
			1 => 64,
			_ => 1024,
		};
		if config.packet_size > max_packet {
			return Err("invalid interrupt packet size");
		}
		let regs = self.regs;
		let dci = config.endpoint * 2 + 1;
		let ring = Ring::new(regs.address64)?;
		let report = DmaPage::new(regs.address64)?;
		let interval = if speed == 3 {
			config.interval.clamp(1, 16) - 1
		} else {
			(config.interval.ilog2() + 3) as u8
		};
		device.prepare_input(regs, 1 | (1 << dci));
		let slot_context = regs.context_size;
		let slot_data = device.input.read32(slot_context);
		device.input.write32(
			slot_context,
			(slot_data & !(0x1f << 27)) | ((dci as u32) << 27),
		);
		let endpoint = regs.context_size * (dci as usize + 1);
		device.input.write32(endpoint, (interval as u32) << 16);
		device.input.write32(
			endpoint + 4,
			(config.packet_size as u32) << 16 | (7 << 3) | (3 << 1),
		);
		device.input.write64(endpoint + 8, ring.page.phys | 1);
		device
			.input
			.write32(endpoint + 16, ((config.packet_size as u32) << 16) | 8);
		/* Keep DMA ownership in the device before publishing the endpoint. */
		device.keyboard = Some(KeyboardEndpoint {
			dci,
			ring,
			report,
			state: keyboard::usb::BootKeyboard::new(),
			pending: 0,
			packet_size: config.packet_size,
		});
		self.device_command(device, CONFIGURE_ENDPOINT)?;
		self.control(device, [0, 9, config.configuration, 0, 0, 0, 0, 0])?;
		self.control(device, [0x21, 0x0b, 0, 0, config.interface, 0, 0, 0])?;
		device.keyboard_transfer(regs);
		Ok(())
	}

	fn disable_device(&mut self, device: Device) {
		if self.failed {
			let halted = self.regs.halt();
			if device.slot != 0 && !halted {
				core::mem::forget(device);
			}
			return;
		}
		if device.slot == 0 {
			return;
		}
		if self
			.command(Trb {
				parameter: 0,
				status: 0,
				control: (DISABLE_SLOT << 10) | ((device.slot as u32) << 24),
			})
			.is_ok()
		{
			self.dcbaa.write64(device.slot as usize * 8, 0);
		} else {
			/* A failed Disable Slot may leave any endpoint DMA active. */
			self.failed = true;
			let _ = self.regs.halt();
			core::mem::forget(device);
		}
	}

	pub(super) fn scan_ports(&mut self) {
		for port in 1..=self.regs.ports {
			if self.failed {
				break;
			}
			let status = self.port_status(port);
			if status & PORT_CONNECTED == 0 || status & (1 << 17) != 0 {
				/* A connect-status change can indicate disconnect/reconnect between polls. */
				if let Some(index) = self.devices.iter().position(|device| device.port == port) {
					let device = self.devices.swap_remove(index);
					self.disable_device(device);
					hal::serial_println!("[xHCI] keyboard disconnected from port {}", port);
				}
				self.attempted[port as usize] = false;
				self.regs.port_write(port, status & PORT_CHANGES);
			}
			if self.failed || status & PORT_CONNECTED == 0 || self.attempted[port as usize] {
				continue;
			}
			self.attempted[port as usize] = true;
			let result = (|| {
				let speed = self.reset_port(port)?;
				let mut device = Device::new(self.regs, port)?;
				let result = self
					.address_device(&mut device, speed)
					.and_then(|_| self.configure_keyboard(&mut device, speed));
				if let Err(error) = result {
					self.disable_device(device);
					return Err(error);
				}
				self.devices.push(device);
				Ok(())
			})();
			match result {
				Ok(()) => {
					hal::serial_println!("[xHCI] USB keyboard ready on port {}", port);
					graphics::kprintln!("[USB] Keyboard ready (port {})", port);
				}
				Err(error) => {
					hal::serial_println!("[xHCI] port {}: {}", port, error);
					graphics::kprintln!("[USB] Port {}: {}", port, error);
				}
			}
		}
	}

	pub(super) fn handle_event(&mut self, event: Trb) {
		if event.kind() == EVENT_TRANSFER {
			let slot = (event.control >> 24) as u8;
			if let Some(device) = self.devices.iter_mut().find(|device| device.slot == slot) {
				device.handle_event(self.regs, event);
			}
		}
	}
}
