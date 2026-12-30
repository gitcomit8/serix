/*
 * init/filesystem.rs - Filesystem & VFS Initialization
 *
 * Provides init_filesystem() which handles:
 * - Registering filesystem drivers (FAT32, ext2, ext4)
 * - Initializing VFS mount table (/ and /dev/)
 * - Setting up page cache
 * - Registering block devices as /dev/sdX plus GPT partitions /dev/sdXN
 */

use alloc::{string::String, sync::Arc, vec::Vec};
use hal::serial_println;
use vfs::INode;

/*
 * init_filesystem - Initialize the filesystem stack
 *
 * Registers all filesystem drivers, sets up the VFS mount table,
 * initializes the page cache, and exposes the VirtIO block device
 * as /dev/sda.
 */
pub fn init_filesystem() {
	serial_println!("--- Filesystem Initialization ---");

	/* Register filesystem drivers */
	fs::fat32::init();
	fs::ext2::init();
	fs::ext4::init();

	/* Boot VFS: RamDir at / and /dev/ */
	vfs::mount("/", Arc::new(vfs::RamDir::new("/")));
	vfs::mount("/dev/", Arc::new(vfs::RamDir::new("dev")));
	serial_println!("VFS: mount table initialized");
	graphics::kprintln!("VFS: / and /dev/ ready");

	/* Initialize page cache (256 pages = 1 MiB) */
	vfs::page_cache::init_page_cache(256);
	serial_println!("VFS: page cache initialized (256 pages)");

	/* Mount these independently so both root replacements preserve them. */
	let proc = Arc::new(vfs::RamDir::new("proc"));
	let serix = Arc::new(vfs::RamDir::new("serix"));
	serix
		.insert("cap-audit", Arc::new(crate::procfs::make_audit_file()))
		.unwrap();
	let network = super::drivers::network_inventory();
	serix.insert("network", Arc::new(vfs::RamFile::new_with_data(network.as_bytes()))).unwrap();
	proc.insert("serix", serix).unwrap();
	vfs::mount_with_flags("/proc", proc, true);
	crate::ramfs::mount();
	for name in ["/tmp", "/root"] {
		vfs::mount(name, Arc::new(vfs::RamDir::new(name)));
	}
}

static LIVE_MODULE: limine::request::ModuleRequest = limine::request::ModuleRequest::new();
pub(super) const LIVE_DISK: &str = "/dev/live";

struct LiveImage(&'static [u8]);

impl fs::BlockDev for LiveImage {
	fn read_block(&self, sector: u64, buf: &mut [u8; 512]) -> bool {
		if sector >= self.sector_count() {
			return false;
		}
		let offset = sector as usize * 512;
		buf.copy_from_slice(&self.0[offset..offset + 512]);
		true
	}

	fn write_block(&self, _: u64, _: &[u8; 512]) -> bool {
		false
	}

	fn sector_count(&self) -> u64 {
		(self.0.len() / 512) as u64
	}
}

/* live_image - Borrow the resident module. The allocator uses only USABLE frames. */
fn live_image() -> Option<LiveImage> {
	resident_module(b"/boot/payload.img").map(LiveImage)
}

fn resident_module(suffix: &[u8]) -> Option<&'static [u8]> {
	let file = LIVE_MODULE
		.get_response()?
		.modules()
		.iter()
		.copied()
		.find(|file| file.path().to_bytes().ends_with(suffix))?;
	let len = usize::try_from(file.size()).ok()?;
	if len == 0 || len > isize::MAX as usize || len % 512 != 0 || file.addr().is_null() {
		return None;
	}
	Some(unsafe {
		core::slice::from_raw_parts(file.addr(), len)
	})
}

/*
 * expose_block_devices - Publish disks and GPT partitions under /dev
 *
 * Each initialized VirtIO block device becomes /dev/sda, /dev/sdb, ... in
 * table order. A validated GPT adds /dev/sda1, /dev/sda2, ... as offset views
 * of the whole disk. Disks without a GPT keep only the whole-disk node, and a
 * rejected table is reported and never exposed.
 */
pub(super) fn expose_block_devices() -> Vec<(String, String, bool)> {
	let mut paths = Vec::new();
	let Some(dev_dir) = vfs::lookup_path("/dev/") else {
		serial_println!("VFS: /dev/ missing, block devices not exposed");
		return paths;
	};

	let virtio_count = drivers::virtio::device_count();
	let nvme_count = drivers::nvme::device_count();
	serial_println!(
		"VFS: {} block device(s) detected ({} VirtIO, {} NVMe)",
		virtio_count + nvme_count,
		virtio_count,
		nvme_count
	);

	let mut physical: Vec<(String, Arc<dyn fs::BlockDev>)> = Vec::new();
	for index in 0..virtio_count {
		let dev: Arc<dyn fs::BlockDev> = Arc::new(fs::VirtioBlockDev::new(index));
		physical.push((fs::disk_name(index), dev));
	}
	for index in 0..nvme_count {
		let dev: Arc<dyn fs::BlockDev> = Arc::new(fs::NvmeBlockDev::new(index));
		physical.push((fs::nvme_name(index), dev));
	}
	#[cfg(feature = "offline-update")]
	if let Some(package) = resident_module(b"/boot/update.bin") {
		match crate::update::install(package, &physical[..virtio_count]) {
			Ok(version) => serial_println!("[update] verified and installed version {}", version),
			Err(reason) => serial_println!("[update] rejected {}", reason),
		}
	}
	let live = live_image().map(|image| {
		let dev: Arc<dyn fs::BlockDev> = Arc::new(image);
		(String::from("live"), dev)
	});
	for (disk_name, disk) in live.into_iter().chain(physical) {
		let sectors = disk.sector_count();

		fs::register_block_device(&alloc::format!("/dev/{}", disk_name), Arc::clone(&disk));
		let disk_node: Arc<dyn INode> = Arc::new(fs::BlockDevINode(Arc::clone(&disk)));
		dev_dir.insert(disk_name.as_str(), disk_node).ok();
		serial_println!("VFS: /dev/{} available ({} sectors)", disk_name, sectors);
		graphics::kprintln!("VFS: /dev/{} ready", disk_name);

		match fs::gpt::read_gpt(&*disk, sectors) {
			Ok(partitions) if !partitions.is_empty() => {
				serial_println!(
					"VFS: /dev/{}: GPT with {} partition(s)",
					disk_name,
					partitions.len()
				);
				for part in partitions {
					let part_name = if disk_name.starts_with("nvme") {
						alloc::format!("{}p{}", disk_name, part.number)
					} else {
						alloc::format!("{}{}", disk_name, part.number)
					};
					paths.push((
						alloc::format!("/dev/{}", disk_name),
						alloc::format!("/dev/{}", part_name),
						part.has_name("serix-data"),
					));
					let dev: Arc<dyn fs::BlockDev> = Arc::new(fs::PartitionDev::new(
						Arc::clone(&disk),
						part.start_lba,
						part.sector_count,
					));
					fs::register_block_device(
						&alloc::format!("/dev/{}", part_name),
						Arc::clone(&dev),
					);
					let node: Arc<dyn INode> = Arc::new(fs::BlockDevINode(dev));
					dev_dir.insert(part_name.as_str(), node).ok();

					/*
					 * Provenance probe: reading the parent at start_lba is
					 * what proves the offset translation is correct.
					 */
					let mut head = [0u8; 8];
					let mut probe = [0u8; 512];
					if disk.read_block(part.start_lba, &mut probe) {
						head.copy_from_slice(&probe[..8]);
					}
					serial_println!(
						"VFS: /dev/{} start={} sectors={} first8={:02x?}",
						part_name,
						part.start_lba,
						part.sector_count,
						head
					);
				}
			}
			Ok(_) => serial_println!("VFS: /dev/{}: GPT without partitions", disk_name),
			Err(fs::gpt::GptError::NoGpt) => {
				serial_println!("VFS: /dev/{}: no GPT, whole-disk device only", disk_name)
			}
			Err(err) => {
				serial_println!("VFS: /dev/{}: GPT rejected ({:?})", disk_name, err);
				graphics::kprintln!("VFS: /dev/{}: GPT rejected", disk_name);
			}
		}
	}
	paths
}
