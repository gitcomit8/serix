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
fn ready() -> Option<bool> {
	let request = CapabilityRef {
		slot: 4,
		generation: 1,
	};
	let ping = IpcMsg {
		id: 11,
		len: 1,
		..Default::default()
	};
	if send_ipc(request, &ping) != 0 {
		return None;
	}
	wait_reply(5, 12).map(|reply| reply[0] != 0)
}

/* wait_reply - Bound startup even if a daemon exits before answering. */
fn wait_reply(slot: usize, expected: i64) -> Option<[u8; IPC_MAX_DATA]> {
	let reply = CapabilityRef {
		slot,
		generation: 1,
	};
	let mut data = [0; IPC_MAX_DATA];
	for _ in 0..1024 {
		serix_yield();
		if try_recv(reply, &mut data) == expected {
			return Some(data);
		}
	}
	None
}

/* main - Switch roots, apply policy and supervise the interactive shell. */
extern "C" fn main(rsp: usize) -> ! {
	unsafe { capture_args(rsp) };
	let disk = core::str::from_utf8(arg(1).unwrap()).unwrap();
	let root = format!("{}2", disk);
	println!("[init] payload {}", disk);
	let data = (2..argc())
		.filter_map(|i| core::str::from_utf8(arg(i)?).ok())
		.find(|path| path.trim_end_matches(|c: char| c.is_ascii_digit()) != disk);
	let args = ["/system/services/ext4d", &root, data.unwrap_or("")];
	let ext = serix_spawn_args(args[0], &args[..if data.is_some() { 3 } else { 2 }]);
	let Some(has_data) = (ext > 0).then(ready).flatten() else {
		println!("[init] ext4d unavailable or readiness timed out");
		exit(1);
	};
	println!("[init] ext4d ready");
	if serix_mount(ROOT_CAP, &root, "/", MOUNT_RDONLY) != 0 {
		println!("[init] cannot mount {}", root);
		exit(1);
	}
	let policy = serix_spawn("/system/services/policyd");
	if policy < 0 || serix_policy_reload(ROOT_CAP, "/etc/serix/policy.toml") != 0 {
		println!("[init] policy setup failed");
		exit(1);
	}
	/* SYS_POLICY_RELOAD also sends MSG_RELOAD to policyd. Require a
	 * successful reply with a nonempty rule set before starting the shell. */
	let rules = wait_reply(7, 0x8000_0004)
		.filter(|reply| reply[0] == 0)
		.map(|reply| u16::from_le_bytes([reply[3], reply[4]]))
		.unwrap_or(0);
	if rules == 0 {
		println!("[init] policyd did not confirm policy");
		exit(1);
	}
	println!("[init] policy applied ({} rules)", rules);
	if !has_data || !data.is_some_and(|path| serix_mount(ROOT_CAP, path, "/mnt", 0) == 0) {
		println!("[init] no data disk, continuing");
	} else {
		for (source, target) in [("/mnt/home", "/home"), ("/mnt/tmp", "/tmp")] {
			if serix_mount(ROOT_CAP, source, target, MOUNT_BIND) != 0 {
				println!("[init] persistent {} unavailable", target);
			}
		}
	}
	if option_env!("SERIX_TEST_GRANTS").is_some() {
		let mut pair = [0; 2];
		assert!(serix_create_port(&mut pair) > 0);
		let port = CapabilityRef {
			slot: pair[0] as usize,
			generation: pair[1] as u32,
		};
		assert!(serix_notify(port, 1) < 0);
		assert!(serix_create_notification_port(&mut pair, 0) > 0);
		assert_eq!(
			serix_notify(
				CapabilityRef {
					slot: pair[0] as usize,
					generation: pair[1] as u32
				},
				1
			),
			0
		);
		println!("[init] IPC grants verified");
	}
	/* Prefer the native executable directory while supporting older live payloads. */
	let bin = opendir(ROOT_CAP, "/ubin")
		.or_else(|error| if error == -3 { opendir(ROOT_CAP, "/bin") } else { Err(error) })
		.unwrap();
	let usr = opendir(ROOT_CAP, "/usr/bin").unwrap();
	loop {
		let probe = if option_env!("SERIX_TEST_GRANTS").is_some() {
			let handle = Handle::result(serix_open(ROOT_CAP, "/bin/core")).unwrap();
			assert_eq!(serix_seek(handle.cap(), 1), 0);
			let map = InheritFile::new(handle.cap(), 8, 1);
			let spawn = |files: &[InheritFile]| {
				spawn_at_with_files(ROOT_CAP, "/usr/bin/rsh", &["rsh"], &[], [None; 3], files)
			};
			assert_eq!(spawn(&[map, map]), -22);
			assert_eq!(spawn(&[InheritFile::new(handle.cap(), 3, 1)]), -22);
			assert_eq!(spawn(&[InheritFile::new(handle.cap(), 8, 1 << 16)]), -22);
			assert_eq!(spawn(&[InheritFile::new(handle.cap(), 8, 1 << 6)]), -2);
			let closed = Handle::result(serix_open(ROOT_CAP, "/bin/core")).unwrap();
			assert_eq!(closed.close(), 0);
			assert_eq!(spawn(&[InheritFile::new(closed.cap(), 8, 1)]), -9);
			Some(handle)
		} else {
			None
		};
		let shell = if let Some(handle) = probe {
			let transient = Handle::result(serix_open(ROOT_CAP, "/bin/core")).unwrap();
			let mut fds = [0; 2];
			let mut caps = [0; 2];
			assert_eq!(serix_pipe(ROOT_CAP, &mut fds, &mut caps), 0);
			let reader = Handle::result(fds[0] as isize).unwrap();
			let writer = Handle::result(fds[1] as isize).unwrap();
			assert_eq!(write(writer.cap(), b"abc"), 3);
			assert_eq!(writer.close(), 0);
			let files = [
				InheritFile::new(handle.cap(), 8, 1),
				InheritFile::new(handle.cap(), 9, 1),
				InheritFile::new(transient.cap(), 10, 1),
				InheritFile::new(reader.cap(), 11, 1),
			];
			let pid =
				spawn_at_with_files(ROOT_CAP, "/usr/bin/rsh", &["rsh"], &[], [None; 3], &files);
			assert_eq!(transient.close(), 0);
			assert_eq!(reader.close(), 0);
			pid
		} else {
			serix_spawn("/usr/bin/rsh")
		};
		if option_env!("SERIX_TEST_GRANTS").is_some() {
			assert_eq!(grant(bin, shell, EXEC_RIGHTS | (1 << 16)), -2);
			assert_eq!(grant(bin, 1, EXEC_RIGHTS), -2);
			assert_eq!(serix_wait(1).0, -10);
		}
		if shell < 0 || grant(bin, shell, EXEC_RIGHTS) < 0 || grant(usr, shell, EXEC_RIGHTS) < 0 {
			println!("[init] cannot start /usr/bin/rsh");
			exit(1);
		}
		loop {
			let (pid, status) = serix_wait(-1);
			let code = status >> 8;
			if pid == shell {
				if let Some(handle) = probe {
					let mut class = [0];
					assert_eq!(read(handle.cap(), &mut class), 1);
					assert_eq!(class, [1]);
					handle.close();
					println!("[init] inherited descriptor cursor verified");
				}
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
