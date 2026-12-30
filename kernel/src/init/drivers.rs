/*
 * init/drivers.rs - Hardware Driver Initialization
 *
 * Provides driver_init() which handles:
 * - PCI bus enumeration
 * - VirtIO block device detection and Phase 1 init
 * - SLUB allocator setup (consumes mapper + allocator)
 * - VirtIO queue setup and interrupt registration
 */

use alloc::string::String;
use core::fmt::Write;
use drivers::pci;
use drivers::virtio::VirtioBlock;
use hal::serial_println;
use x86_64::VirtAddr;
use x86_64::structures::paging::Size4KiB;

static NETWORK: spin::Once<String> = spin::Once::new();

pub(super) fn network_inventory() -> &'static str {
	NETWORK.get().map(String::as_str).unwrap_or("")
}

/*
 * driver_init - Initialize hardware drivers
 * @phys_mem_offset: HHDM virtual address offset
 * @mapper: Page table mapper (consumed — transferred to global PageAllocator)
 * @allocator: Physical frame allocator (consumed — transferred to global PageAllocator)
 *
 * Enumerates PCI devices, detects VirtIO block devices,
 * initializes the SLUB allocator, and sets up VirtIO queues.
 */
pub unsafe fn driver_init(
	phys_mem_offset: VirtAddr,
	mut mapper: x86_64::structures::paging::mapper::OffsetPageTable<'static>,
	mut allocator: ::memory::heap::StaticBootFrameAllocator,
) {
	serial_println!("--- Driver Initialization ---");

	/* Enumerate PCI bus */
	let devices = pci::enumerate_pci();
	serial_println!("PCI BUS SCANNED: {} devices found", devices.len());
	graphics::kprintln!("PCI: {} devices found", devices.len());
	let mut network = String::new();
	for dev in &devices {
		/* Report the exact PCI function, including OEM subsystem IDs. Class 02:80
		 * alone does not identify the radio or its required firmware. */
		if matches!(dev.class_code, 0x02 | 0x0d) && dev.read_u8(0x0e) & 0x7f == 0 {
			let sub = (dev.read_u16(0x2c), dev.read_u16(0x2e));
			let rev = dev.read_u8(0x08);
			let _ = writeln!(
				network,
				"{:02x}:{:02x}.{} class={:02x}{:02x} id={:04x}:{:04x} sub={:04x}:{:04x} rev={:02x}",
				dev.bus,
				dev.device,
				dev.function,
				dev.class_code,
				dev.subclass,
				dev.vendor_id,
				dev.device_id,
				sub.0,
				sub.1,
				rev
			);
			if dev.class_code == 2
				&& dev.subclass == 0x80
				&& drivers::iwl::reference_device((dev.vendor_id, dev.device_id), sub, rev)
			{
				let base = dev
					.bar_info(0)
					.filter(|bar| bar.kind != pci::BarKind::Io)
					.map_or(0, |bar| bar.base);
				let mut page = None;
				let result = drivers::iwl::identify(dev.read_u16(4), base, |offset| {
					use x86_64::structures::paging::Translate;
					let regs = page.get_or_insert_with(|| {
						let addr = phys_mem_offset.as_u64().checked_add(base)?;
						let virt = VirtAddr::try_new(addr).ok()?;
						super::memory::map_mmio_range(
							&mut mapper,
							&mut allocator,
							base,
							virt,
							4096,
						);
						(mapper.translate_addr(virt)?.as_u64() == base).then(|| virt.as_ptr::<u8>())
					});
					let Some(regs) = *regs else {
						return u32::MAX;
					};
					core::ptr::read_volatile(regs.add(offset).cast::<u32>())
				});
				match result {
					Ok((hw, rf)) => {
						let _ = writeln!(network, "Intel BZ hw_rev={hw:08x} rf_id={rf:08x}");
					}
					Err(reason) => {
						let _ = writeln!(network, "Intel BZ probe skipped: {reason}");
					}
				}
			}
		}
		let class = dev.class();
		if matches!(class, pci::DeviceClass::Nvme | pci::DeviceClass::Xhci) {
			let bar0 = dev.bar_info(0);
			let msix = dev.msix_info();
			serial_println!(
				"PCI {:?} {:02x}:{:02x}.{} BAR0={:?} MSI-X={:?}",
				class,
				dev.bus,
				dev.device,
				dev.function,
				bar0,
				msix
			);
		}
	}

	if network.is_empty() {
		network.push_str("No PCI network controllers detected\n");
	}
	serial_println!("[net] PCI inventory\n{}", network);
	NETWORK.call_once(|| network);

	/* MMIO mapper closure — maps physical bars to virtual addresses */
	let mut mmio_mapper = |phys: u64, size: u64| -> *mut u8 {
		let virt = phys_mem_offset + phys;
		super::memory::map_mmio_range(&mut mapper, &mut allocator, phys, virt, size);
		virt.as_mut_ptr()
	};

	/* Phase 1: PCI discovery + VirtIO feature negotiation (no DMA) */
	let mut net = None;
	for &dev in &devices {
		if dev.class() == pci::DeviceClass::Xhci {
			drivers::xhci::discover(dev, &mut mmio_mapper);
		}
		if net.is_none() && dev.vendor_id == 0x1af4 && dev.device_id == 0x1041 {
			net = drivers::virtio::net::Config::discover(dev, &mut mmio_mapper);
		}
		if let Some(blk) = VirtioBlock::init(dev, &mut mmio_mapper, phys_mem_offset.as_u64()) {
			let index = drivers::virtio::store_global(blk);
			serial_println!("VirtIO: Phase 1 init complete (device {})", index);
			graphics::kprintln!("VirtIO: block device {} detected", index);
		}
	}

	/* Transfer mapper + frame allocator to global PageAllocator for SLUB */
	::memory::init_page_allocator(mapper, allocator);
	::memory::slub::init();

	/* Phase 2: Allocate virtqueues now that SLUB is available */
	drivers::virtio::setup_queues_global();
	drivers::virtio::register_interrupt();

	/* Initialize NVMe after DMA allocation becomes available. */
	drivers::nvme::init(&devices);
	if let Some(config) = net {
		config.start(phys_mem_offset.as_u64());
	}
}
