/* Installed only on disposable images by scripts/userland-smoke.py. */
#![no_std]
#![no_main]

use ulib::*;

#[global_allocator]
static ALLOCATOR: heap::BumpAllocator = heap::BumpAllocator;

#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
	println!("[probe] volume test failed");
	exit(1)
}

entry!(main);

extern "C" fn main(_: usize) -> ! {
	let dir = opendir(ROOT_CAP, "/bin").unwrap();
	let mut data = [0; 256];
	assert!(readdir(dir, &mut data) > 0);
	assert!(open_at(dir, "../etc").is_err());
	assert!(opendir(dir.0.cap(), "ls").is_err());
	let elf = open_at(dir, "ls").unwrap();
	let alias = elf.dup().unwrap();
	assert_eq!(read(elf.cap(), &mut data[..1]), 1);
	assert_eq!(read(alias.cap(), &mut data[..3]), 3);
	assert_eq!(&data[..3], b"ELF");
	assert_eq!(dir.0.close(), 0);
	let fresh = opendir(ROOT_CAP, "/bin").unwrap();
	assert_eq!(fresh.0.cap().slot, dir.0.cap().slot);
	assert_eq!(readdir(dir, &mut data), -9);
	assert!(readdir(fresh, &mut data) > 0);
	println!("[probe] directory and duplicate handles verified");
	let policy = serix_open(ROOT_CAP, "/etc/serix/policy.toml");
	assert!(policy > 0);
	let ro = Handle::result(policy).unwrap().cap();
	assert!(write(ro, b"no") < 0);
	assert!(serix_mount(ROOT_CAP, "/dev/sda1", "/", 0) < 0);
	assert!(serix_policy_reload(ROOT_CAP, "/etc/serix/policy.toml") < 0);
	let file = serix_open(ROOT_CAP, "/mnt/probe");
	assert!(file > 0);
	let rw = Handle::result(file).unwrap().cap();
	assert_eq!(write(rw, b"updated"), 7);
	assert_eq!(serix_seek(rw, 0), 0);
	let mut buf = [0; 7];
	assert_eq!(read(rw, &mut buf), 7);
	assert_eq!(&buf, b"updated");
	println!("[probe] read-only root, writable data and restricted admin verified");
	exit(0)
}
