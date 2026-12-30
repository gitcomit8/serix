#![no_std]
#![no_main]

extern crate alloc;
#[cfg(feature = "accounts")]
#[path = "support/accounts.rs"]
mod accounts;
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

const REPLY_POLLS: usize = 1024;

/* wait_reply - Bound startup even if a daemon exits before answering. */
fn wait_reply(slot: usize, expected: i64) -> Option<[u8; IPC_MAX_DATA]> {
	let reply = CapabilityRef {
		slot,
		generation: 1,
	};
	let mut data = [0; IPC_MAX_DATA];
	for _ in 0..REPLY_POLLS {
		serix_yield();
		if try_recv(reply, &mut data) == expected {
			return Some(data);
		}
	}
	None
}

/* Provision only missing directories, leaving existing files untouched. */
fn ensure_dir(parent: &str, name: &str) -> bool {
	let Ok(dir) = opendir(ROOT_CAP, parent) else { return false; };
	let result = match opendir(dir.0.cap(), name) {
		Ok(child) => { child.0.close(); true }
		Err(-3) => serix_mkdir(dir.0.cap(), name) == 0,
		Err(_) => false,
	};
	dir.0.close();
	result
}

fn provision_home() -> bool {
	if !ensure_dir("/mnt", "home") || !ensure_dir("/mnt/home", "ayaan") { return false; }
	for namespace in ["bin", "config", "cache", "data"] {
		if !ensure_dir("/mnt/home", namespace) || !ensure_dir(&format!("/mnt/home/{}", namespace), "ayaan") {
			return false;
		}
	}
	true
}

/* Clear stale volatile state so a disk-backed tmp starts empty. */
fn purge_tmp() -> usize {
	purge_dir(ROOT_CAP, "/mnt/tmp", 0)
}

/* purge_dir - Recursively remove every entry in one directory. Directories are
 * always opened from the admin root capability so each handle carries the
 * metadata right unlink and rmdir require. Entries are collected before
 * deletion because the directory cursor indexes the freshly computed listing
 * and deletions shift later entries. */
fn purge_dir(parent: CapabilityRef, path: &str, depth: usize) -> usize {
	if depth > 8 {
		return 0;
	}
	let Ok(dir) = opendir(parent, path) else { return 0; };
	let mut buf = [0u8; 512];
	let mut names: alloc::vec::Vec<(u8, alloc::string::String)> = alloc::vec::Vec::new();
	loop {
		let n = readdir(dir, &mut buf);
		if n <= 0 {
			break;
		}
		let mut rest = &buf[..n as usize];
		while !rest.is_empty() {
			if rest.len() < 20 {
				break;
			}
			let len = u16::from_le_bytes(rest[16..18].try_into().unwrap()) as usize;
			if !(20..=rest.len()).contains(&len) {
				break;
			}
			let d_type = rest[18];
			let raw = rest[19..len].split(|b| *b == 0).next().unwrap_or(&[]);
			if let Ok(child) = core::str::from_utf8(raw) {
				if child.is_empty() || matches!(child, "." | "..") || child.contains(['/', '\0']) {
					continue;
				}
				names.push((d_type, alloc::string::String::from(child)));
			}
			rest = &rest[len..];
		}
	}
	let mut removed = 0;
	for (d_type, child) in names {
		if d_type == 4 {
			removed += purge_dir(parent, &format!("{}/{}", path, child), depth + 1);
			if serix_rmdir(dir.0.cap(), &child) == 0 {
				removed += 1;
			}
		} else if serix_unlink(dir.0.cap(), &child) == 0 {
			removed += 1;
		}
	}
	dir.0.close();
	removed
}

/* One replacement per boot. Drain the dead server's queues before reload. */
fn restart_policy(restarts: &mut usize) -> i64 {
	if *restarts != 0 {
		println!("[init] policy restart limit reached");
		exit(1);
	}
	*restarts += 1;
	for slot in [6, 7] {
		let cap = CapabilityRef { slot, generation: 1 };
		let mut data = [0; IPC_MAX_DATA];
		let mut drained = 0;
		while drained < REPLY_POLLS && try_recv(cap, &mut data) >= 0 {
			drained += 1;
		}
		if drained == REPLY_POLLS {
			println!("[init] policy queue did not drain");
			exit(1);
		}
		println!("[init] policy slot={} drained={}", slot, drained);
	}
	println!("[init] restarting policyd count={}", *restarts);
	start_policy(restarts, false)
}

/* Require a fresh, nonempty policy before returning the supervised PID. */
fn start_policy(restarts: &mut usize, inject: bool) -> i64 {
	let path = "/system/services/policyd";
	let policy = if inject {
		serix_spawn_args(path, &[path, "--exit-on-request"])
	} else {
		serix_spawn(path)
	};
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
		/* Only replace a confirmed dead server. Never race a slow peer. */
		if inject {
			assert_eq!(serix_wait_nohang(policy).0, 0);
			println!("[init] stalled policy request timed out after {} polls", REPLY_POLLS);
			let cap = CapabilityRef { slot: 6, generation: 1 };
			let release = IpcMsg { id: 0xfeed, len: 1, ..Default::default() };
			assert_eq!(send_ipc(cap, &release), 0);
		}
		let mut result = serix_wait_nohang(policy);
		if inject {
			for _ in 0..REPLY_POLLS {
				if result.0 != 0 {
					break;
				}
				serix_yield();
				result = serix_wait_nohang(policy);
			}
		}
		let (pid, status) = result;
		if pid == policy && *restarts == 0 {
			if inject {
				assert_eq!(status >> 8, 42);
				/* A stale failure reply must not satisfy the replacement request. */
				let cap = CapabilityRef { slot: 7, generation: 1 };
				let stale = IpcMsg { id: 0x8000_0004, len: 1, ..Default::default() };
				assert_eq!(send_ipc(cap, &stale), 0);
			}
			println!("[init] policyd exited {} during reload", status >> 8);
			return restart_policy(restarts);
		}
		println!("[init] policyd did not confirm policy");
		exit(1);
	}
	println!("[init] policy applied ({} rules)", rules);
	policy
}

/* main - Switch roots, apply policy and supervise the interactive shell. */
extern "C" fn main(rsp: usize) -> ! {
	unsafe { capture_args(rsp) };
	let disk = core::str::from_utf8(arg(1).unwrap()).unwrap();
	let root = format!("{}2", disk);
	println!("[init] payload {}", disk);
	let data = arg(2).and_then(|path| core::str::from_utf8(path).ok());
	let provision = arg(3) == Some(b"--provision-data");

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
	let mut restarts = 0;
	let mut policy = start_policy(&mut restarts, option_env!("SERIX_TEST_POLICY_EXIT").is_some());
	let mounted = has_data && data.is_some_and(|path| serix_mount(ROOT_CAP, path, "/mnt", 0) == 0);
	if !mounted {
		println!("[init] no data disk, continuing");
	} else {
		let home_ready = !provision || provision_home();
		let tmp_ready = !provision || ensure_dir("/mnt", "tmp");
		if tmp_ready {
			/* /tmp is volatile by contract; the disk-backed bind mount must
			 * not carry stale state from a previous session. */
			let removed = purge_tmp();
			if removed > 0 {
				println!("[init] purged {} stale /tmp entries", removed);
			}
		}
		for (source, target, ready) in [("/mnt/home", "/home", home_ready), ("/mnt/tmp", "/tmp", tmp_ready)] {
			if !ready || serix_mount(ROOT_CAP, source, target, MOUNT_BIND) != 0 {
				println!("[init] persistent {} unavailable", target);
			}
		}
		if option_env!("SERIX_TEST_GRANTS").is_some() && provision {
			/* Hardlink on the writable data partition: create, link, unlink. */
			let mnt = opendir(ROOT_CAP, "/mnt").unwrap();
			assert!(open_at(mnt, "linksrc").is_err());
			let src = open_output(mnt, "linksrc", false).unwrap();
			assert_eq!(write(src.cap(), b"linked"), 6);
			assert_eq!(serix_link(src.cap(), mnt.0.cap(), "linkdst"), 0);
			assert_eq!(serix_rename(mnt.0.cap(), "linkdst", "linksrc"), -22);
			assert_eq!(serix_rename(mnt.0.cap(), "linkdst", "renamed"), 0);
			assert!(open_at(mnt, "linkdst").is_err());
			let via_link = open_at(mnt, "renamed").unwrap();
			let mut linked = [0u8; 6];
			assert_eq!(read(via_link.cap(), &mut linked), 6);
			assert_eq!(&linked, b"linked");
			assert_eq!(serix_unlink(mnt.0.cap(), "renamed"), 0);
			assert!(open_at(mnt, "linksrc").is_ok());
			assert_eq!(serix_unlink(mnt.0.cap(), "linksrc"), 0);
			assert_eq!(serix_mkdir(mnt.0.cap(), "emptydir"), 0);
			assert_eq!(serix_rename(mnt.0.cap(), "emptydir", "moveddir"), 0);
			assert_eq!(serix_rmdir(mnt.0.cap(), "moveddir"), 0);
			println!("[init] hardlink verified");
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
	if option_env!("SERIX_TEST_IP").is_some() {
		let path = "/system/services/netcheck";
		let grant = [InheritFile::new(ROOT_CAP, 8, net::NETWORK),
			InheritFile::new(ROOT_CAP, 9, 1 << 23)];
		for mode in ["deny", "allow"] {
			let files = if mode == "deny" { &grant[..0] } else { &grant[..] };
			let pid = spawn_at_with_files(ROOT_CAP, path, &[path, mode], &[], [None; 3], files);
			assert!(pid > 0);
			assert_eq!(serix_wait(pid), (pid, 0));
		}
		println!("[init] network checks passed");
	}
	#[cfg(feature = "accounts")]
	accounts::supervise(mounted);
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
			if pid == policy {
				println!("[init] policyd exited {}", code);
				policy = restart_policy(&mut restarts);
			}
		}
	}
}
