#![no_std]
#![no_main]

extern crate alloc;
use alloc::format;
use ulib::*;

#[global_allocator]
static ALLOCATOR: heap::BumpAllocator = heap::BumpAllocator;

#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
	exit(1)
}

entry!(main);

/* ready - Require a reply from the daemon after its filesystem probe. */
fn ready() -> bool {
	let request = CapabilityRef { slot: 4, generation: 1 };
	let reply = CapabilityRef { slot: 5, generation: 1 };
	let ping = IpcMsg { id: 11, len: 1, ..Default::default() };
	if send_ipc(request, &ping) != 0 {
		return false;
	}
	for _ in 0..1024 {
		serix_yield();
		if try_recv(reply, &mut [0; IPC_MAX_DATA]) == 12 {
			return true;
		}
	}
	false
}

/* main - Switch roots, apply policy and supervise the interactive shell. */
extern "C" fn main(rsp: usize) -> ! {
	unsafe { capture_args(rsp) };
	let disk = core::str::from_utf8(arg(1).unwrap()).unwrap();
	let root = format!("{}2", disk);
	println!("[init] payload {}", disk);
	let ext = serix_spawn_args("/sbin/ext4d", &["/sbin/ext4d", &root]);
	if ext < 0 || !ready() {
		println!("[init] ext4d unavailable or readiness timed out");
		exit(1);
	}
	println!("[init] ext4d ready");
	if serix_mount(ROOT_CAP, &root, "/", MOUNT_RDONLY) != 0 {
		println!("[init] cannot mount {}", root);
		exit(1);
	}
	let data = if disk == "/dev/sda" { "/dev/sdb" } else { "/dev/sda" };
	if serix_mount(ROOT_CAP, data, "/mnt", 0) != 0 {
		println!("[init] no data disk, continuing");
	}
	let policy = serix_spawn("/sbin/policyd");
	if policy < 0 || serix_policy_reload(ROOT_CAP, "/etc/serix/policy.toml") != 0 {
		println!("[init] policy setup failed");
		exit(1);
	}
	println!("[init] policy applied");
	loop {
		let shell = serix_spawn("/usr/bin/rsh");
		if shell < 0 {
			println!("[init] cannot start /usr/bin/rsh");
			exit(1);
		}
		loop {
			let (pid, status) = serix_wait(-1);
			let code = status >> 8;
			if pid == shell {
				println!("[init] rsh exited {}, restarting", code);
				break;
			}
			if pid == ext || pid < 0 {
				println!("[init] ext4d lost or wait failed ({})", code);
				exit(1);
			}
			println!("[init] policyd exited {}", code);
		}
	}
}
