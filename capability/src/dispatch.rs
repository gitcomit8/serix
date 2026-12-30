/*
 * Serix System Call Numbers
 *
 * Grouped by subsystem. These are Serix-native numbers — not Linux-compatible.
 * Both this table and ulib/src/lib.rs must be kept in sync.
 *
 * Process group (0–9):
 *   0  EXIT        Terminate the calling process
 *   1  YIELD       Voluntarily yield the CPU to the scheduler
 *   2  GETPID      Return the calling task's ID
 *   3  GETPPID     Return the parent task's ID
 *   4  SPAWN       Create a new process from an ELF path on the VFS
 *   5  WAIT        Wait for a child process to exit
 *   6  EXEC        Replace the current process image
 *   7  CLOCK_TICKS Read the monotonic BSP tick count
 *   8  SLEEP_TICKS Block for a relative number of ticks
 *
 * File I/O group (10–19):
 *   10 OPEN        Open a VFS path, return an fd
 *   11 CLOSE       Close an fd
 *   12 READ        Read bytes from an fd into a user buffer
 *   13 WRITE       Write bytes from a user buffer to an fd
 *   14 SEEK        Set the file offset for an fd
 *   15 DUP         Duplicate an fd to the next available descriptor
 *   16 DUP2        Duplicate an fd to a specific descriptor number
 *   17 PIPE        Create a unidirectional pipe, return [read_fd, write_fd]
 *   18 GETDENTS    Read directory entries in dirent64 format
 *
 * Filesystem group (20–29):
 *   20 MKDIR       Create a directory at the given VFS path
 *   21 UNLINK      Delete a file at the given VFS path
 *
 * IPC group (30–39):
 *   30 SEND        Send a message to an IPC port
 *   31 RECV        Receive a message from an IPC port (non-blocking)
 *   32 RECV_BLOCK  Receive a message from an IPC port (blocking)
 */
pub const SYS_EXIT: u64 = 0;
pub const SYS_YIELD: u64 = 1;
pub const SYS_GETPID: u64 = 2;
pub const SYS_GETPPID: u64 = 3;
pub const SYS_SPAWN: u64 = 4;
pub const SYS_WAIT: u64 = 5;
pub const SYS_EXEC: u64 = 6;
pub const SYS_CLOCK_TICKS: u64 = 7;
pub const SYS_SLEEP_TICKS: u64 = 8;
pub const SYS_FORK: u64 = 9;

pub const SYS_OPEN: u64 = 10;
pub const SYS_CLOSE: u64 = 11;
pub const SYS_READ: u64 = 12;
pub const SYS_WRITE: u64 = 13;
pub const SYS_SEEK: u64 = 14;
pub const SYS_DUP: u64 = 15;
pub const SYS_DUP2: u64 = 16;
pub const SYS_PIPE: u64 = 17;
pub const SYS_GETDENTS: u64 = 18;

pub const SYS_MKDIR: u64 = 20;
pub const SYS_UNLINK: u64 = 21;
pub const SYS_RMDIR: u64 = 22;
pub const SYS_FORMAT: u64 = 23;

/* Memory management group (90-99): */
pub const SYS_MMAP: u64 = 90;
pub const SYS_MUNMAP: u64 = 91;

/* File utility group (92): */
pub const SYS_FILE_READ: u64 = 92;

/* Policy management group (93-94): */
pub const SYS_POLICY_RELOAD: u64 = 93;

/* Mount group (94-95): */
pub const SYS_MOUNT: u64 = 94;
pub const SYS_UMOUNT: u64 = 95;
pub const SYS_POWER: u64 = 96;

pub const SYS_OPENDIR: u64 = 19;
pub const SYS_READDIR: u64 = 24;
pub const SYS_OPEN_OUTPUT: u64 = 25;
pub const SYS_LINK: u64 = 26;
pub const SYS_SEND: u64 = 30;
pub const SYS_RECV: u64 = 31;
pub const SYS_RECV_BLOCK: u64 = 32;
pub const SYS_CREATE_PORT: u64 = 33;
pub const SYS_CREATE_NOTIFICATION_PORT: u64 = 34;
pub const SYS_GRANT: u64 = 36;
pub const SYS_NOTIFY: u64 = 35;
pub const SYS_SIGNAL: u64 = 37;
pub const SYS_RENAME: u64 = 40;
pub const SYS_FSYNC: u64 = 39;
pub const SYS_CLONE: u64 = 38;
pub const SYS_FD_FLAGS: u64 = 41;
pub const SYS_THREAD_WORD: u64 = 42;
pub const SYS_FOREGROUND: u64 = 43;
pub const SYS_WALL_MS: u64 = 45;
pub const SYS_SET_WALL_MS: u64 = 46;
pub const SYS_SOCKET: u64 = 44;

/* ------------------------------------------------------------------ */
/*  Capability authorization metadata                                  */
/* ------------------------------------------------------------------ */

/// The object class a protected syscall must derive from validated
/// authority. This table is intentionally exhaustive: adding a dispatcher
/// arm requires deciding whether it is unprotected or which authority it
/// consumes before implementation can proceed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SyscallAuthorization {
	Unknown,
	Unprotected,
	Port { rights: crate::Rights },
	Capability { rights: crate::Rights },
}

/// authorization_for - The mandatory authorization class for a syscall.
///
/// Object identity is supplied by the validated capability record, never by
/// a raw syscall object identifier.  Unlisted calls fail closed.
pub const fn authorization_for(nr: u64) -> SyscallAuthorization {
	use crate::Rights;
	match nr {
		SYS_EXIT | SYS_YIELD | SYS_GETPID | SYS_GETPPID | SYS_CLOCK_TICKS | SYS_SLEEP_TICKS
		| SYS_THREAD_WORD | SYS_WALL_MS => SyscallAuthorization::Unprotected,
		SYS_SPAWN | SYS_EXEC | SYS_FORK | SYS_CLONE => SyscallAuthorization::Capability {
			rights: Rights::SPAWN,
		},
		SYS_SIGNAL | SYS_FOREGROUND => SyscallAuthorization::Capability { rights: Rights::SIGNAL },
		SYS_SET_WALL_MS => SyscallAuthorization::Capability { rights: Rights::SET_TIME },
		SYS_SOCKET => SyscallAuthorization::Capability { rights: Rights::NETWORK },
		SYS_WAIT => SyscallAuthorization::Capability {
			rights: Rights::WAIT,
		},
		SYS_OPEN | SYS_OPENDIR => SyscallAuthorization::Capability {
			rights: Rights::LOOKUP,
		},
		SYS_CLOSE | SYS_FD_FLAGS => SyscallAuthorization::Capability { rights: Rights(0) },
		SYS_READ | SYS_GETDENTS | SYS_READDIR => SyscallAuthorization::Capability {
			rights: Rights::READ,
		},
		SYS_WRITE | SYS_FSYNC => SyscallAuthorization::Capability {
			rights: Rights::WRITE,
		},
		SYS_SEEK => SyscallAuthorization::Capability {
			rights: Rights::SEEK,
		},
		SYS_DUP | SYS_DUP2 => SyscallAuthorization::Capability {
			rights: Rights::DUP,
		},
		SYS_PIPE => SyscallAuthorization::Capability {
			rights: Rights::PIPE,
		},
		SYS_RENAME | SYS_MKDIR | SYS_UNLINK | SYS_RMDIR | SYS_LINK => SyscallAuthorization::Capability {
			rights: Rights::METADATA,
		},
		SYS_OPEN_OUTPUT => SyscallAuthorization::Capability { rights: Rights::CREATE_OUTPUT },
		SYS_FORMAT => SyscallAuthorization::Capability {
			rights: Rights::PLATFORM_ADMIN,
		},
		SYS_POWER => SyscallAuthorization::Capability { rights: Rights::POWER },
		SYS_MOUNT | SYS_UMOUNT => SyscallAuthorization::Capability {
			rights: Rights::PLATFORM_ADMIN,
		},
		SYS_MMAP => SyscallAuthorization::Capability {
			rights: Rights::MMAP,
		},
		SYS_MUNMAP => SyscallAuthorization::Capability {
			rights: Rights::MUNMAP,
		},
		SYS_FILE_READ => SyscallAuthorization::Capability {
			rights: Rights::READ,
		},
		SYS_POLICY_RELOAD => SyscallAuthorization::Capability {
			rights: Rights::PLATFORM_ADMIN,
		},
		SYS_SEND => SyscallAuthorization::Port {
			rights: Rights::SEND,
		},
		SYS_RECV | SYS_RECV_BLOCK => SyscallAuthorization::Port {
			rights: Rights::RECV,
		},
		SYS_CREATE_PORT | SYS_CREATE_NOTIFICATION_PORT => SyscallAuthorization::Capability {
			rights: Rights::CONTROL,
		},
		SYS_NOTIFY => SyscallAuthorization::Port {
			rights: Rights::NOTIFY,
		},
		SYS_GRANT => SyscallAuthorization::Capability {
			rights: Rights::DELEGATE,
		},
		_ => SyscallAuthorization::Unknown,
	}
}

/* authorize - Resolve the object in this task's namespace before touching user memory. */
pub fn authorize(
	store: &crate::CapabilityStore,
	space: &crate::cspace::CapabilitySpace,
	caller: u64,
	reference: crate::CapabilityRef,
	descriptor: SyscallAuthorization,
	now: u64,
) -> Result<crate::CapabilityRecord, u64> {
	use crate::{
		CapabilityType,
		syscall::{ERRNO_EBADF, ERRNO_EPERM},
	};
	let id = space.resolve(reference).map_err(|_| ERRNO_EBADF)?;
	let record = store.lookup(id).ok_or(ERRNO_EBADF)?;
	let (object, required_rights, operation) = match (descriptor, record.cap_type) {
		(SyscallAuthorization::Capability { rights }, CapabilityType::Inode { ptr }) => {
			(ptr, rights, "inode")
		}
		(SyscallAuthorization::Port { rights }, CapabilityType::IpcPort { port_id, .. })
			if rights != crate::Rights::NOTIFY =>
		{
			(port_id, rights, "ipc")
		}
		(SyscallAuthorization::Port { rights }, CapabilityType::AsyncNotification { port_id })
			if rights == crate::Rights::NOTIFY || rights == crate::Rights::RECV =>
		{
			(port_id, rights, "notify")
		}
		_ => return Err(ERRNO_EPERM),
	};
	let request = crate::CapabilityRequest {
		object: crate::ObjectId(object),
		required_rights,
		operation,
		caller,
		expected_type: Some(record.cap_type),
		expected_rights: None,
	};
	let result = crate::validate::validate_resolved(record, reference, &request, now);
	crate::syscall::audit_result(result, caller, request, now).map(|validated| validated.record)
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::{
		CapabilityHandle, CapabilityStore, CapabilityType, Rights, cspace::CapabilitySpace,
	};

	#[test]
	fn syscall_authority_matrix() {
		use SyscallAuthorization::*;
		let expected = [
			(4, Rights::SPAWN),
			(5, Rights::WAIT),
			(6, Rights::SPAWN),
			(9, Rights::SPAWN),
			(10, Rights::LOOKUP),
			(11, Rights(0)),
			(12, Rights::READ),
			(13, Rights::WRITE),
			(14, Rights::SEEK),
			(15, Rights::DUP),
			(16, Rights::DUP),
			(17, Rights::PIPE),
			(18, Rights::READ),
			(19, Rights::LOOKUP),
			(20, Rights::METADATA),
			(21, Rights::METADATA),
			(22, Rights::METADATA),
			(23, Rights::PLATFORM_ADMIN),
			(24, Rights::READ),
			(25, Rights::CREATE_OUTPUT),
			(26, Rights::METADATA),
			(30, Rights::SEND),
			(31, Rights::RECV),
			(32, Rights::RECV),
			(33, Rights::CONTROL),
			(34, Rights::CONTROL),
			(35, Rights::NOTIFY),
			(36, Rights::DELEGATE),
			(37, Rights::SIGNAL),
			(38, Rights::SPAWN),
			(39, Rights::WRITE),
			(40, Rights::METADATA),
			(41, Rights(0)),
			(43, Rights::SIGNAL),
			(44, Rights::NETWORK),
			(46, Rights::SET_TIME),
			(90, Rights::MMAP),
			(91, Rights::MUNMAP),
			(92, Rights::READ),
			(93, Rights::PLATFORM_ADMIN),
			(94, Rights::PLATFORM_ADMIN),
			(95, Rights::PLATFORM_ADMIN),
			(96, Rights::POWER),
		];
		for nr in 0..=100 {
			let descriptor = authorization_for(nr);
			let Some(&(_, rights)) = expected.iter().find(|&&(n, _)| n == nr) else {
				assert_eq!(descriptor, if nr < 4 || matches!(nr, 7 | 8 | 42 | 45) { Unprotected } else { Unknown });
				continue;
			};
			let inode = CapabilityType::Inode { ptr: 42 };
			let ipc = CapabilityType::IpcPort {
				port_id: 42,
				can_send: true,
				can_recv: true,
			};
			let (kind, wrong) = match nr {
				30..=32 => (ipc, inode),
				35 => (CapabilityType::AsyncNotification { port_id: 42 }, inode),
				_ => (inode, ipc),
			};
			assert_eq!(
				descriptor,
				if kind == inode {
					Capability { rights }
				} else {
					Port { rights }
				}
			);
			let store = CapabilityStore::new();
			let mut space = CapabilitySpace::new();
			for (index, (ty, mask, allowed)) in [
				(kind, rights, true),
				(wrong, rights, false),
				(kind, Rights(0), matches!(nr, 11 | 41)),
			]
			.into_iter()
			.enumerate()
			{
				let record =
					store.mint_root(CapabilityHandle::new([index as u8 + 1; 16]), ty, mask, 20);
				let slot = space.insert(record.id, false).unwrap();
				let token = space.reference(slot).unwrap();
				assert_eq!(
					authorize(&store, &space, 1, token, descriptor, 1).is_ok(),
					allowed,
					"syscall {nr}"
				);
				assert!(authorize(&store, &space, 1, token, descriptor, 20).is_err());
				store.revoke(record.id);
				assert!(authorize(&store, &space, 1, token, descriptor, 1).is_err());
				space.remove(slot);
				assert_eq!(
					authorize(&store, &space, 1, token, descriptor, 1).unwrap_err(),
					crate::syscall::ERRNO_EBADF
				);
			}
		}
	}
}
