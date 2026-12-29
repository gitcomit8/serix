/* One console. Only a SIGNAL-authorized parent can give its direct children
 * foreground access. The IRQ path publishes Ctrl-C without taking task locks. */
use crate::syscall::{ERRNO_EBUSY, ERRNO_ECHILD};
use spin::Mutex;
use task::scheduler;

pub const LIMIT: usize = 16;

struct Foreground {
	owner: u64,
	members: [u64; LIMIT],
	interrupted: bool,
}

static GROUP: Mutex<Foreground> = Mutex::new(Foreground {
	owner: 0,
	members: [0; LIMIT],
	interrupted: false,
});

/* Validate the full group before changing console access. */
pub fn assign(ids: &[u64]) -> u64 {
	let owner = scheduler::current_task_id();
	let Some(parent) = scheduler::current_task_arc() else {
		return ERRNO_ECHILD;
	};
	{
		let task = parent.lock();
		if ids.iter().any(|id| *id == 0 || !task.children.contains(id)) {
			return ERRNO_ECHILD;
		}
	}
	let mut group = GROUP.lock();
	if group.owner != 0 && group.owner != owner {
		return ERRNO_EBUSY;
	}
	group.owner = if ids.is_empty() { 0 } else { owner };
	group.members.fill(0);
	group.members[..ids.len()].copy_from_slice(ids);
	group.interrupted = false;
	keyboard::clear_interrupt();
	0
}

pub fn release(owner: u64) {
	let mut group = GROUP.lock();
	if group.owner == owner {
		group.owner = 0;
		group.members.fill(0);
		group.interrupted = false;
	}
}

pub fn can_read(pid: u64) -> bool {
	let group = GROUP.lock();
	group.owner == 0 || group.members.contains(&pid)
}

/* A pipe reader woken by peer exit must also observe the group interrupt. */
pub fn interrupted(pid: u64) -> bool {
	let group = GROUP.lock();
	group.interrupted && group.members.contains(&pid)
}

/* Foreground wait yields between polls so USB input also works without an IRQ. */
pub fn poll(owner: u64, pid: i64) -> bool {
	{
		let group = GROUP.lock();
		if group.owner != owner || !group.members.contains(&(pid as u64)) {
			return false;
		}
	}
	if keyboard::take_interrupt() {
		let members = {
			let mut group = GROUP.lock();
			group.interrupted = true;
			group.members
		};
		for id in members.into_iter().filter(|id| *id != 0) {
			scheduler::signal_child(owner, id, 2);
		}
	}
	true
}
