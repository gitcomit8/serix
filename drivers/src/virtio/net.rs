/* Modern VirtIO Ethernet, one outstanding frame per direction. */
use super::*;
use crate::virtqueue::{VIRTQ_DESC_F_WRITE, alloc_dma_page};

const HEADER: usize = 12;
const MAX: usize = 1514;
const MAC: u32 = 1 << 5;

pub struct Config {
	common: *mut VirtioCommonCfg,
	notify: *mut u8,
	length: u32,
	stride: u32,
	mac: *mut u8,
	status: Option<*const u16>,
}

struct Queue {
	ring: Virtqueue,
	bell: *mut u16,
	page: *mut u8,
	phys: u64,
	index: u16,
	pending: Option<u16>,
}

pub struct Ethernet {
	pub mac: [u8; 6],
	status: Option<*const u16>,
	rx: Queue,
	tx: Queue,
}

/* DMA pages and MMIO mappings live for the entire boot. Access is exclusive. */
unsafe impl Send for Ethernet {}
static NIC: Once<Mutex<Ethernet>> = Once::new();

pub fn device() -> Option<&'static Mutex<Ethernet>> {
	NIC.get()
}

impl Config {
	/* Called once during PCI discovery, before the allocator takes the mapper. */
	pub unsafe fn discover(
		dev: PciDevice,
		map: &mut impl FnMut(u64, u64) -> *mut u8,
	) -> Option<Self> {
		unsafe {
			let mut common = None;
			let mut notify = None;
			let mut mac = None;
			let mut status = None;
			let mut pos = dev.find_capability(9)?;
			for _ in 0..48 {
				if !(0x40..=0xfc).contains(&pos) || pos % 4 != 0 {
					return None;
				}
				if dev.read_u8(pos) == 9 {
					let kind = dev.read_u8(pos + 3);
					if matches!(kind, 1 | 2 | 4) {
						let need = if kind == 2 { 20 } else { 16 };
						if pos as usize + need > 256 || (dev.read_u8(pos + 2) as usize) < need {
							return None;
						}
						let bar = dev.read_u8(pos + 4);
						let off = dev.read_u32(pos + 8) as u64;
						let len = dev.read_u32(pos + 12);
						if off % 4 != 0 || off + len as u64 > dev.memory_bar_size(bar)? {
							return None;
						}
						let addr = dev.bar_info(bar)?.base.checked_add(off)?;
						match kind {
							1 if len >= 56 => common = Some(map(addr, 56).cast()),
							2 if (2..=65536).contains(&len) => {
								notify = Some((map(addr, len as u64), len, dev.read_u32(pos + 16)))
							}
							4 if len >= 6 => {
								let base = map(addr, len.min(8) as u64);
								mac = Some(base);
								if len >= 8 && addr % 2 == 0 {
									status = Some(base.wrapping_add(6).cast_const().cast());
								}
							}
							_ => return None,
						}
					}
				}
				pos = dev.read_u8(pos + 1);
				if pos == 0 {
					let (notify, length, stride) = notify?;
					let cfg = Self {
						common: common?,
						notify,
						length,
						stride,
						mac: mac?,
						status,
					};
					dev.enable_polled_dma();
					return Some(cfg);
				}
			}
			None
		}
	}

	/* Negotiate only modern framing and the configured MAC. No offloads. */
	unsafe fn setup(&self, hhdm: u64) -> Option<Ethernet> {
		unsafe {
			let c = self.common;
			let status = &raw mut (*c).device_status;
			write_volatile(status, 0);
			if !(0..10000).any(|_| read_volatile(status) == 0) {
				return None;
			}
			write_volatile(status, STATUS_ACKNOWLEDGE);
			let driver = STATUS_ACKNOWLEDGE | STATUS_DRIVER;
			write_volatile(status, driver);
			let mut carrier = None;
			for (word, mut bits) in [(0, MAC), (1, 1)] {
				write_volatile(&raw mut (*c).device_feature_select, word);
				let offered = read_volatile(&raw const (*c).device_feature);
				/* VIRTIO_NET_F_STATUS is optional. */
				if word == 0 && offered & (1 << 16) != 0 && self.status.is_some() {
					carrier = self.status;
					bits |= 1 << 16;
				}
				if offered & bits != bits {
					return None;
				}
				write_volatile(&raw mut (*c).driver_feature_select, word);
				write_volatile(&raw mut (*c).driver_feature, bits);
			}
			write_volatile(status, driver | STATUS_FEATURES_OK);
			if read_volatile(status) != driver | STATUS_FEATURES_OK {
				return None;
			}
			let mac = core::array::from_fn(|i| read_volatile(self.mac.add(i)));
			let mut nic = Ethernet {
				status: carrier,
				mac,
				rx: self.queue(0, hhdm)?,
				tx: self.queue(1, hhdm)?,
			};
			write_volatile(status, driver | STATUS_FEATURES_OK | STATUS_DRIVER_OK);
			nic.rx.submit(MAX)?;
			Some(nic)
		}
	}

	unsafe fn queue(&self, index: u16, hhdm: u64) -> Option<Queue> {
		unsafe {
			let c = self.common;
			write_volatile(&raw mut (*c).queue_select, index);
			if read_volatile(&raw const (*c).queue_size) < 8 {
				return None;
			}
			let off = (read_volatile(&raw const (*c).queue_notify_off) as u32)
				.checked_mul(self.stride)?;
			if off > self.length - 2 || off % 2 != 0 {
				return None;
			}
			let bell = self.notify.add(off as usize).cast();
			let page = alloc_dma_page(hhdm)?;
			let ring = Virtqueue::allocate(8, hhdm)?;
			write_volatile(&raw mut (*c).queue_size, 8);
			for (lo, hi, addr) in [
				(
					&raw mut (*c).queue_desc_lo,
					&raw mut (*c).queue_desc_hi,
					ring.desc_phys,
				),
				(
					&raw mut (*c).queue_avail_lo,
					&raw mut (*c).queue_avail_hi,
					ring.avail_phys,
				),
				(
					&raw mut (*c).queue_used_lo,
					&raw mut (*c).queue_used_hi,
					ring.used_phys,
				),
			] {
				write_volatile(lo, addr as u32);
				write_volatile(hi, (addr >> 32) as u32);
			}
			write_volatile(&raw mut (*c).queue_enable, 1);
			Some(Queue {
				ring,
				bell,
				page,
				phys: page as u64 - hhdm,
				index,
				pending: None,
			})
		}
	}

	/* Called with the same HHDM offset used for discovery, after allocator init. */
	pub unsafe fn start(self, hhdm: u64) {
		let Some(mut nic) = (unsafe { self.setup(hhdm) }) else {
			hal::serial_println!("virtio-net: setup failed");
			return;
		};
		hal::serial_println!("virtio-net: ready {:02x?}", nic.mac);
		if option_env!("SERIX_TEST_NET") == Some("1") {
			hal::serial_println!("virtio-net: exchange {:?}", nic.exchange());
		}
		NIC.call_once(|| Mutex::new(nic));
	}
}

impl Queue {
	fn submit(&mut self, len: usize) -> Option<()> {
		let flags = if self.index == 0 {
			VIRTQ_DESC_F_WRITE
		} else {
			0
		};
		self.pending = Some(
			self.ring
				.push_chain(&[(self.phys, (HEADER + len) as u32, flags)])?,
		);
		core::sync::atomic::fence(Ordering::SeqCst);
		unsafe {
			write_volatile(self.bell, self.index);
		}
		Some(())
	}

	/* Never recycle a page on an unexpected completion or timeout. */
	fn complete(&mut self) -> Option<usize> {
		let head = self.pending?;
		let (id, len) = self.ring.pop_used()?;
		if id != head as u32 {
			return None;
		}
		self.ring.free_chain(head);
		self.pending = None;
		Some(len as usize)
	}
}

impl Ethernet {
	/* Devices without negotiated status are always considered connected. */
	pub fn link_up(&self) -> bool {
		self.status
			.is_none_or(|p| unsafe { read_volatile(p) & 1 != 0 })
	}

	/* Poll before reserving the sole TX page for a protocol response. */
	pub fn can_send(&mut self) -> bool {
		self.tx.pending.is_none() || self.tx.complete().is_some()
	}

	/* Nonblocking. A busy transmit queue leaves ownership with the device. */
	pub fn send(&mut self, data: &[u8]) -> Option<()> {
		if !(60..=MAX).contains(&data.len()) {
			return None;
		}
		if self.tx.pending.is_some() {
			self.tx.complete()?;
		}
		unsafe {
			core::ptr::copy_nonoverlapping(data.as_ptr(), self.tx.page.add(HEADER), data.len());
		}
		self.tx.submit(data.len())
	}

	/* Discard invalid lengths and return the buffer to the device. */
	pub fn receive(&mut self, out: &mut [u8]) -> Option<usize> {
		let len = self.rx.complete()?.saturating_sub(HEADER);
		let valid = (14..=MAX).contains(&len) && len <= out.len();
		if valid {
			unsafe {
				core::ptr::copy_nonoverlapping(self.rx.page.add(HEADER), out.as_mut_ptr(), len);
			}
		}
		self.rx.submit(MAX)?;
		valid.then_some(len)
	}

	/* Opt-in isolated peer fixture. Exercise ring wrap and both frame sizes. */
	fn exchange(&mut self) -> Option<()> {
		let peer = [2, 0, 0, 0, 0, 1];
		let mut buf = [0; MAX];
		for seq in 0..20u8 {
			let len = if seq % 2 == 0 { 60 } else { MAX };
			let mut frame = [seq; MAX];
			frame[..6].copy_from_slice(&peer);
			frame[6..12].copy_from_slice(&self.mac);
			frame[12..14].copy_from_slice(&[0x88, 0xb5]);
			self.send(&frame[..len])?;
			frame[..6].copy_from_slice(&self.mac);
			frame[6..12].copy_from_slice(&peer);
			frame[14] ^= 0xff;
			let n = (0..5_000_000).find_map(|_| self.receive(&mut buf))?;
			if n != len || buf[..n] != frame[..n] {
				return None;
			}
		}
		Some(())
	}
}
