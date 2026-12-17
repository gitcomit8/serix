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
	/* The first dynamic grants in this fresh process have generations 1 and 2. */
	let policy = serix_open(ROOT_CAP, "/etc/serix/policy.toml");
	assert!(policy > 0);
	let ro = CapabilityRef {
		slot: policy as usize,
		generation: 1,
	};
	assert!(write(ro, b"no") < 0);
	assert!(serix_mount(ROOT_CAP, "/dev/sda1", "/", 0) < 0);
	assert!(serix_policy_reload(ROOT_CAP, "/etc/serix/policy.toml") < 0);
	let file = serix_open(ROOT_CAP, "/mnt/probe");
	assert!(file > 0);
	let rw = CapabilityRef {
		slot: file as usize,
		generation: 2,
	};
	assert_eq!(write(rw, b"updated"), 7);
	assert_eq!(serix_seek(rw, 0), 0);
	let mut buf = [0; 7];
	assert_eq!(read(rw, &mut buf), 7);
	assert_eq!(&buf, b"updated");
	println!("[probe] read-only root, writable data and restricted admin verified");
	exit(0)
}
