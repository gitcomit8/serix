/*
 * init/scheduler.rs - Scheduler & Task Initialization
 *
 * Provides init_scheduler() which handles:
 * - Legacy global scheduler initialization
 * - Per-CPU run queue setup
 * - Kernel stack region allocation
 * - Boot task creation with IPC ports
 * - Starting disk init or the recovery shell
 */

use alloc::sync::Arc;
use task::Scheduler;
use hal::serial_println;

/*
 * init_scheduler - Initialize the task scheduler and spawn initial processes
 *
 * The per-CPU scheduler (task::scheduler) performs all real scheduling and
 * context switching. The legacy global `task::Scheduler` is initialized for
 * compatibility only; nothing in the boot path adds tasks to it.
 *
 * Creates the boot task placeholder before launching init.
 */
pub fn init_scheduler() {
	/* Initialize system calls */
	crate::syscall::init_syscalls();

	/* Initialize global task scheduler */
	Scheduler::init_global();
	unsafe {
		task::scheduler::init(core::ptr::addr_of!(crate::gdt::PER_CPU_DATA) as usize, 0);
	}
	graphics::kprintln!("Scheduler: initialized");

	/* Create boot task, IPC ports, and seed run queue */
	let _boot_task = super::process::init_boot_task();
	drop(_boot_task); /* boot_task already seeded the run queue */

	for attempt in 1..=3 {
		match boot_payload() {
			Ok(pid) => {
				serial_println!("[boot] /sbin/init pid={}", pid);
				return;
			}
			Err(reason) => serial_println!("[boot] scan {}/3: {}", attempt, reason),
		}
		if attempt < 3 {
			for _ in 0..100_000 {
				core::hint::spin_loop();
			}
		}
	}
	serial_println!("[boot] retries exhausted, starting kshell");
	crate::kshell::spawn_kshell().expect("recovery shell");
}

/* boot_payload - Probe private read-only mounts, dropping rejected roots. */
fn boot_payload() -> Result<u64, &'static str> {
	use fs::FsDriver;
	let mut reason = "no ext2 partition with /SERIX.MRK";
	for index in 0..drivers::virtio::device_count() {
		let disk = alloc::format!("/dev/{}", fs::disk_name(index));
		let Some(dev) = fs::lookup_block_device(&disk) else { continue };
		let Ok(parts) = fs::gpt::read_gpt(&*dev, dev.sector_count()) else { continue };
		for part in parts {
			let path = alloc::format!("{}{}", disk, part.number);
			let Some(dev) = fs::lookup_block_device(&path) else { continue };
			if !fs::ext2::Ext2Driver.probe(&*dev) {
				continue;
			}
			let Some(root) = fs::ext2::Ext2Driver.mount(dev) else { continue };
			let root = Arc::new(vfs::ReadOnlyINode::new(root));
			use vfs::INode;
			if !root.lookup("SERIX.MRK").is_some_and(|n| n.metadata() == vfs::FileType::File) {
				continue;
			}
			serial_println!("[boot] {} /SERIX.MRK", path);
			let valid = |name| {
				let mut magic = [0; 4];
				root.lookup("sbin").and_then(|dir| dir.lookup(name))
					.is_some_and(|file| file.metadata() == vfs::FileType::File
						&& file.read(0, &mut magic) == 4 && magic == *b"\x7fELF")
			};
			if !valid("init") {
				reason = "missing or invalid /sbin/init";
				continue;
			}
			if !valid("ext4d") {
				reason = "missing or invalid /sbin/ext4d";
				continue;
			}
			let previous = vfs::lookup_path("/").unwrap();
			vfs::mount_with_flags("/", root, true);
			let partitions = ext4_partitions();
			let mut args = alloc::vec!["/sbin/init", disk.as_str()];
			args.extend(partitions.iter().map(|path| path.as_str()));
			match crate::process::spawn_user_process_args(
				"/sbin/init", 0, &args, &[],
			) {
				Ok(pid) => return Ok(pid),
				Err(err) => {
					vfs::mount("/", previous);
					reason = err;
				}
			}
		}
	}
	Err(reason)
}

/* ext4_partitions - Advertise supported GPT partitions in enumeration order. */
fn ext4_partitions() -> alloc::vec::Vec<alloc::string::String> {
	use fs::FsDriver;
	let mut paths = alloc::vec::Vec::new();
	for index in 0..drivers::virtio::device_count() {
		let disk = alloc::format!("/dev/{}", fs::disk_name(index));
		let Some(dev) = fs::lookup_block_device(&disk) else { continue };
		let Ok(parts) = fs::gpt::read_gpt(&*dev, dev.sector_count()) else { continue };
		for part in parts {
			let path = alloc::format!("{}{}", disk, part.number);
			if let Some(dev) = fs::lookup_block_device(&path) {
				if fs::ext4::Ext4Driver.probe(&*dev)
					&& fs::ext4::Superblock::read(&*dev).is_some_and(|sb| sb.journal_block().is_none())
				{
					paths.push(path);
				}
			}
		}
	}
	paths
}
