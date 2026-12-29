#![no_std]
#![no_main]

extern crate alloc;
use alloc::format;
use core::sync::atomic::{AtomicUsize, Ordering};
use ulib::{posix as p, *};

#[global_allocator]
static ALLOCATOR: heap::BumpAllocator = heap::BumpAllocator;

#[panic_handler]
fn panic(info: &core::panic::PanicInfo) -> ! {
	println!("[portable] failure {}", info);
	exit(1)
}

entry!(main);

#[repr(align(16))]
struct Stack([u8; 16384]);
static mut STACKS: [Stack; 2] = [Stack([0; 16384]), Stack([0; 16384])];
static READY: AtomicUsize = AtomicUsize::new(0);

/* Both threads must be live before either checks its private word. */
extern "C" fn thread(index: usize) -> ! {
	assert_eq!(serix_replace_thread_word(index), 0);
	READY.fetch_add(1, Ordering::Release);
	while READY.load(Ordering::Acquire) != 2 {
		serix_yield();
	}
	for _ in 0..32 {
		serix_yield();
		assert_eq!(serix_thread_word(), index);
	}
	exit(index as i32)
}

/* Use separate stacks and reject a request to give stdout read authority. */
fn threads() {
	let mut children = [0; 2];
	for i in 0..2 {
		let base = unsafe { (&raw mut STACKS[i].0).cast::<u8>() };
		let launch = |grants: &[ForkGrant]| unsafe {
			serix_clone_thread(SEARCH_DIRS[0], thread, i + 1, base, 16384, grants)
		};
		if i == 0 {
			assert!(launch(&[ForkGrant::new(STDOUT_CAP, 1)]) < 0);
		}
		children[i] = launch(&[ForkGrant::new(STDOUT_CAP, 2)]);
		assert!(children[i] > 0);
	}
	for (i, pid) in children.into_iter().enumerate() {
		assert_eq!(p::waitpid(pid, false), Ok((pid, ((i + 1) as i32) << 8)));
	}
	assert_eq!(serix_thread_word(), 77);
	println!("[portable] two thread words, shared barrier and joins passed");
}

static PAGE: SharedPage = SharedPage::zeroed();

/* Check rollback, explicit sharing and ordinary fork isolation on the same page. */
fn shared_page() {
	let out = ForkGrant::new(STDOUT_CAP, 2);
	assert!(serix_fork_shared(SEARCH_DIRS[0], &[out, out], &PAGE) < 0);
	PAGE.0[0].store(11, Ordering::Release);
	for shared in [true, false, true] {
		let child = if shared {
			serix_fork_shared(SEARCH_DIRS[0], &[out], &PAGE)
		} else {
			serix_fork(SEARCH_DIRS[0], &[out])
		};
		if child == 0 {
			assert_eq!(PAGE.0[0].load(Ordering::Acquire), 11);
			PAGE.0[0].store(29, Ordering::Release);
			exit(0);
		}
		assert!(child > 0);
		assert_eq!(serix_wait(child), (child, 0));
		let observed = PAGE.0[0].swap(11, Ordering::AcqRel);
		assert_eq!(observed, if shared { 29 } else { 11 });
	}
	println!("[portable] shared page survived child exit and private fork stayed isolated");
}

fn token(fd: p::Fd) -> alloc::string::String {
	let cap = fd.0.cap();
	format!("{}", (cap.generation as u64) << 32 | cap.slot as u64)
}

fn inherited(index: usize) -> p::Fd {
	let text = core::str::from_utf8(arg(index).unwrap()).unwrap();
	p::Fd(Handle::result(text.parse().unwrap()).unwrap())
}

/* The replacement image receives tokens as data, never as new grants. */
fn replaced() -> ! {
	let (closed, kept) = (inherited(1), inherited(2));
	assert_eq!(serix_thread_word(), 0);
	assert_eq!(p::getfd(closed), Err(p::EBADF));
	assert_eq!(p::read(closed, &mut [0]), Err(p::EBADF));
	let mut magic = [0; 4];
	assert_eq!(p::read(kept, &mut magic), Ok(4));
	assert_eq!(&magic, b"\x7fELF");
	assert_eq!(p::write(kept, b"x"), Err(p::EACCES));
	println!("[portable] exec closed only marked descriptor");
	exit(23)
}

extern "C" fn main(rsp: usize) -> ! {
	unsafe { capture_args(rsp) };
	if argc() == 3 {
		replaced();
	}
	assert_eq!(serix_replace_thread_word(77), 0);
	assert_eq!(serix_foreground(ROOT_CAP, &[1]), -10);
	assert_eq!(serix_foreground(ROOT_CAP, &[1; 17]), -22);
	threads();
	shared_page();
	assert_eq!(p::openat(ROOT_CAP, "/bin/absent").unwrap_err(), p::ENOENT);
	let marked = p::openat(ROOT_CAP, "/bin/core").unwrap();
	let kept = p::openat(ROOT_CAP, "/bin/core").unwrap();
	p::setfd(marked, p::FD_CLOEXEC).unwrap();
	let alias = p::Fd(marked.0.dup().unwrap());
	assert_eq!(p::getfd(alias), Ok(0));
	assert_eq!(p::setfd(alias, 2), Err(p::Errno(22)));
	p::close(alias).unwrap();
	p::setfd(kept, p::FD_CLOEXEC).unwrap();
	p::setfd(kept, 0).unwrap();
	assert_eq!(exec_at(SEARCH_DIRS[1], "absent", &["absent"], &[]), -3);
	assert_eq!(p::getfd(marked), Ok(1));
	assert_eq!(serix_thread_word(), 77);
	let grants = [
		ForkGrant::new(STDOUT_CAP, 2),
		ForkGrant::new(SEARCH_DIRS[1], EXEC_RIGHTS),
		ForkGrant::new(marked.0.cap(), 1),
		ForkGrant::new(kept.0.cap(), 1),
	];
	let pid = p::fork(SEARCH_DIRS[1], &grants).unwrap();
	if pid == 0 {
		assert_eq!(p::getfd(marked), Ok(1));
		assert_eq!(p::getfd(kept), Ok(0));
		serix_replace_thread_word(99);
		let argv = ["rsh", &token(marked), &token(kept)];
		panic!(
			"exec returned {}",
			exec_at(SEARCH_DIRS[1], "rsh", &argv, &[])
		);
	}
	assert_eq!(p::waitpid(pid, false), Ok((pid, 23 << 8)));
	assert_eq!(p::waitpid(pid, true), Err(p::ECHILD));
	assert_eq!(p::read(marked, &mut [0]), Ok(1));
	assert_eq!(p::getfd(marked), Ok(1));
	let mut byte = [0];
	assert_eq!(p::read(kept, &mut byte), Ok(1));
	assert_eq!(byte, [2]);
	p::close(marked).unwrap();
	let fresh = p::openat(ROOT_CAP, "/bin/core").unwrap();
	assert_eq!(fresh.0.cap().slot, marked.0.cap().slot);
	assert_ne!(fresh.0.cap().generation, marked.0.cap().generation);
	assert_eq!(p::setfd(marked, 1), Err(p::EBADF));
	assert_eq!(p::getfd(fresh), Ok(0));
	p::close(fresh).unwrap();
	p::close(kept).unwrap();
	println!("[portable] file and process checks passed");
	exit(0)
}
