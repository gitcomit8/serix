/* Small POSIX-style Rust interface. Preserve native generation tokens and
 * require explicit authority for directory lookup and process creation. */
use crate::{CapabilityRef, ForkGrant, Handle};

#[derive(Debug, PartialEq, Eq)]
pub struct Errno(pub i32);

pub const EBADF: Errno = Errno(9);
pub const ENOENT: Errno = Errno(2);
pub const EACCES: Errno = Errno(13);
pub const ECHILD: Errno = Errno(10);
pub const FD_CLOEXEC: i32 = 1;

fn error(code: isize) -> Errno {
	match code {
		-2 => EACCES,
		-3 => ENOENT,
		other => Errno((-other) as i32),
	}
}

fn result(value: isize) -> Result<usize, Errno> {
	if value < 0 {
		Err(error(value))
	} else {
		Ok(value as usize)
	}
}

/* File descriptors retain the kernel's generation across fork. */
#[derive(Debug, Clone, Copy)]
pub struct Fd(pub Handle);

pub fn openat(dir: CapabilityRef, path: &str) -> Result<Fd, Errno> {
	Handle::result(crate::serix_open(dir, path))
		.map(Fd)
		.map_err(error)
}

pub fn read(fd: Fd, bytes: &mut [u8]) -> Result<usize, Errno> {
	result(crate::read(fd.0.cap(), bytes) as isize)
}

pub fn write(fd: Fd, bytes: &[u8]) -> Result<usize, Errno> {
	result(crate::write(fd.0.cap(), bytes))
}

pub fn close(fd: Fd) -> Result<(), Errno> {
	result(fd.0.close()).map(|_| ())
}

pub fn getfd(fd: Fd) -> Result<i32, Errno> {
	result(crate::serix_fd_flags(fd.0.cap(), None)).map(|flags| flags as i32)
}

pub fn setfd(fd: Fd, flags: i32) -> Result<(), Errno> {
	if flags & !FD_CLOEXEC != 0 {
		return Err(Errno(22));
	}
	result(crate::serix_fd_flags(fd.0.cap(), Some(flags != 0))).map(|_| ())
}

pub fn fork(dir: CapabilityRef, grants: &[ForkGrant]) -> Result<i64, Errno> {
	result(crate::serix_fork(dir, grants) as isize).map(|pid| pid as i64)
}

/* Preserve the encoded status for callers that inspect child exit codes. */
pub fn waitpid(pid: i64, nohang: bool) -> Result<(i64, i32), Errno> {
	let (child, status) = if nohang {
		crate::serix_wait_nohang(pid)
	} else {
		crate::serix_wait(pid)
	};
	result(child as isize)?;
	Ok((child, status))
}
