/* Native ABI diagnostic, also used on disposable images by userland-smoke.py. */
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

extern "C" fn main(rsp: usize) -> ! {
	unsafe { capture_args(rsp) };
	let interactive = arg(0) == Some(b"selftest");
	if interactive && arg(1) == Some(b"inherit") {
		let cap = CapabilityRef { slot: 8, generation: 1 };
		let mut magic = [0; 3];
		assert_eq!(read(cap, &mut magic), 3);
		assert_eq!(&magic, b"ELF");
		assert_eq!(write(cap, b"x"), -2);
		assert_eq!(serix_seek(cap, 0), -2);
		println!("[probe] inherited descriptor authority verified");
		exit(0);
	}
	let data_test = !interactive || arg(1) == Some(b"data");
	/* Every protected number must reject a stale token before touching pointers. */
	for nr in [
		4usize, 5, 6, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23, 24, 25, 26, 30, 31, 32, 33, 34,
		35, 36, 37, 38, 90, 91, 92, 93, 94, 95, 96, 999,
	] {
		let result: isize;
		unsafe {
			core::arch::asm!("syscall",inlateout("rax") nr=>result,in("rdi") 3usize,in("rsi") 99usize,
				in("rdx") 0usize,in("r10") 0usize,in("r8") 0usize,out("rcx") _,out("r11") _);
		}
		assert_eq!(result, if nr == 999 { -38 } else { -9 });
	}
	assert_eq!(serix_power(ROOT_CAP, PowerAction::Shutdown), -2);
	assert_eq!(serix_power(ROOT_CAP, PowerAction::Reboot), -2);
	assert_eq!(serix_signal(ROOT_CAP, 1, 9), -2);
	assert!(serix_spawn("/system/services/policyd") < 0);
	let native = opendir(ROOT_CAP, "/ubin").unwrap();
	assert_eq!(spawn_at(native.0.cap(), "hello", &["hello"], &[]), -2);
	assert_eq!(exec_at(native.0.cap(), "hello", &["hello"], &[]), -2);
	assert_eq!(serix_fork(native.0.cap(), &[]), -2);
	assert_eq!(native.0.close(), 0);
	println!("[probe] native executable lookup cannot grant spawn");
	assert!(serix_wait(1).0 < 0);
	assert!(try_recv(ROOT_CAP, &mut [0; IPC_MAX_DATA]) < 0);
	println!("[probe] syscall gate verified");
	let dir = opendir(ROOT_CAP, "/bin").unwrap();
	let mut data = [0; 256];
	assert!(readdir(dir, &mut data) > 0);
	assert!(open_at(dir, "../etc").is_err());
	for name in ["../etc", "/sbin", "a/b", ".", ".."] {
		assert_eq!(serix_open(dir.0.cap(), name), -2);
	}
	assert_eq!(serix_open(dir.0.cap(), "ls\0junk"), -22);
	assert!(opendir(ROOT_CAP, "/bin//../usr/./bin/").is_ok());
	assert!(opendir(dir.0.cap(), "ls").is_err());
	let elf = open_at(dir, "ls").unwrap();
	/* A live readable descriptor must still reject an unmapped output pointer. */
	let result: isize;
	let cap = elf.cap();
	unsafe {
		core::arch::asm!("syscall", inlateout("rax") 12usize => result,
			in("rdi") cap.slot, in("rsi") cap.generation as usize, in("rdx") 0x1000usize,
			in("r10") 1usize, out("rcx") _, out("r11") _);
	}
	assert_eq!(result, -14);
	let alias = elf.dup().unwrap();
	assert_eq!(read(elf.cap(), &mut data[..1]), 1);
	assert_eq!(read(alias.cap(), &mut data[..3]), 3);
	assert_eq!(&data[..3], b"ELF");
	let target = open_at(dir, "cat").unwrap();
	let replacement = alias.dup_to(target).unwrap();
	assert_eq!(read(target.cap(), &mut data) as isize, -9);
	assert!(alias.dup_to(target).is_err());
	assert_eq!(replacement.close(), 0);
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
	if data_test {
		let path = if interactive { "/mnt/serix-selftest" } else { "/mnt/probe" };
		let file = serix_open(ROOT_CAP, path);
		assert!(file > 0);
		let rw = Handle::result(file).unwrap().cap();
		assert_eq!(write(rw, b"updated"), 7);
		assert_eq!(serix_seek(rw, 0), 0);
		let mut buf = [0; 7];
		assert_eq!(read(rw, &mut buf), 7);
		assert_eq!(&buf, b"updated");
		println!("[probe] writable data verified");
	}

	let ram = opendir(ROOT_CAP, "/ramfs").unwrap();
	let scratch = open_output(ram, "serix-selftest", false).unwrap();
	assert_eq!(serix_seek(scratch.cap(), 4094), 0);
	assert_eq!(write(scratch.cap(), b"cross"), 5);
	assert_eq!(serix_seek(scratch.cap(), 1usize << 40), 0);
	assert_eq!(write(scratch.cap(), b"over quota"), 0);
	assert_eq!(scratch.close(), 0);
	let scratch = open_at(ram, "serix-selftest").unwrap();
	assert_eq!(serix_seek(scratch.cap(), 4090), 0);
	let mut page_edge = [0xff; 9];
	assert_eq!(read(scratch.cap(), &mut page_edge), 9);
	assert_eq!(&page_edge, b"\0\0\0\0cross");
	assert_eq!(read(scratch.cap(), &mut page_edge), 0);
	assert_eq!(scratch.close(), 0);
	let scratch = open_output(ram, "serix-selftest", false).unwrap();
	assert_eq!(write(scratch.cap(), b"new"), 3);
	assert_eq!(scratch.close(), 0);
	let scratch = open_at(ram, "serix-selftest").unwrap();
	assert_eq!(read(scratch.cap(), &mut page_edge), 3);
	assert_eq!(&page_edge[..3], b"new");
	assert_eq!(scratch.close(), 0);
	assert_eq!(ram.0.close(), 0);
	println!("[probe] bounded ramfs growth, zero fill and truncation verified");
	let source = Handle::result(serix_open(ROOT_CAP, "/bin/core")).unwrap();
	let copy_path = if interactive { "/tmp/serix-selftest-copy" } else { "/tmp/copy" };
	let copy = Handle::result(serix_open(ROOT_CAP, copy_path)).unwrap();
	let mut original = [0u8; 512];
	let mut copied = [0u8; 512];
	let mut total = 0;
	loop {
		let n = read(source.cap(), &mut original);
		let m = read(copy.cap(), &mut copied);
		assert!(n <= original.len() && m == n);
		assert_eq!(&original[..n], &copied[..m]);
		if n == 0 { break; }
		total += n;
	}
	assert!(total > 4096);
	println!("[probe] pipeline bytes verified");
	if !interactive {
		/* Hardlink on the writable data partition: create, link, unlink. */
		let mnt = opendir(ROOT_CAP, "/mnt").unwrap();
		let src = open_output(mnt, "linksrc", false).unwrap();
		assert_eq!(write(src.cap(), b"linked"), 6);
		assert_eq!(serix_link(src.cap(), mnt.0.cap(), "linkdst"), 0);
		let via_link = open_at(mnt, "linkdst").unwrap();
		let mut linked = [0u8; 6];
		assert_eq!(read(via_link.cap(), &mut linked), 6);
		assert_eq!(&linked, b"linked");
		assert_eq!(serix_unlink(mnt.0.cap(), "linkdst"), 0);
		assert!(open_at(mnt, "linksrc").is_ok());
		println!("[probe] hardlink verified");
		assert_eq!(serix_unlink(mnt.0.cap(), "linksrc"), 0);
	}
	println!("[probe] read-only root and restricted admin verified");
	println!("[probe] selftest complete");
	exit(0)
}
