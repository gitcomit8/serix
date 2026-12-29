/*
 * fd.rs - Global File Descriptor Table
 *
 * Maps task IDs and C-space slots to open file state. IPC grants share
 * the slot namespace. Dynamic handles include the generation in bits 32..62.
 */

extern crate alloc;

use alloc::collections::BTreeMap;
use alloc::sync::Arc;
use spin::Mutex;
use vfs::INode;

/*
 * STDIO_GENERATION - Generation carried by the well-known stdio capabilities
 *
 * ulib's STDIN_CAP/STDOUT_CAP/STDERR_CAP are (slot, generation) = (0..2, 1)
 * and are part of the userspace ABI, so the kernel must place those three
 * capabilities with this generation instead of the per-insert counter.
 */
const STDIO_GENERATION: u32 = 1;

/*
 * struct OpenFile - Per-fd state
 * @inode: VFS node backing this descriptor
 * @offset: Current read/write cursor position
 * @cap_id: CapabilityId for this open file (for syscall authorization)
 */
pub struct OpenFile {
	pub inode: Arc<dyn INode>,
	pub offset: Arc<Mutex<usize>>,
	/// CapabilityId for this open file. Used by the syscall layer to
	/// resolve the file through the caller's cspace during authorization.
	pub cap_id: Option<capability::types::CapabilityId>,
}

impl OpenFile {
	/* A shared cursor may be held across blocking filesystem IPC. Yield
	 * while waiting so its owner can resume on this same CPU. */
	pub fn lock_offset(&self) -> spin::MutexGuard<'_, usize> {
		loop {
			if let Some(offset) = self.offset.try_lock() { return offset; }
			task::task_yield();
		}
	}
}

/*
 * FD_TABLE - Global file descriptor table keyed by (task_id, fd)
 */
static FD_TABLE: Mutex<BTreeMap<(u64, u64), Arc<OpenFile>>> = Mutex::new(BTreeMap::new());

use capability::{CapabilityHandle, CapabilityType, Rights, global_cap_store};

/* Count open descriptors across processes, including inherited duplicates. */
pub fn open_count() -> usize {
	FD_TABLE.lock().len()
}

fn token(slot: usize, generation: u32) -> u64 {
	((generation as u64) << 32) | slot as u64
}

pub fn get(tid: u64, slot: u64) -> Option<Arc<OpenFile>> {
	FD_TABLE.lock().get(&(tid, slot)).cloned()
}

/* install - The C-space owns slot allocation, including holes left by IPC. */
fn install(tid: u64, file: Arc<OpenFile>, target: Option<u64>) -> Option<u64> {
	let task = task::scheduler::current_task_arc()?;
	let space = task.lock().cspace.clone();
	let mut space = space.lock();
	let id = file.cap_id?;
	let mut table = FD_TABLE.lock();
	let slot = if let Some(dest) = target {
		let index = dest as u32 as usize;
		let (_, generation) = space.get(index)?;
		if generation as u64 != dest >> 32 || !table.contains_key(&(tid, index as u64)) {
			return None;
		}
		space.replace(index, id)?;
		index
	} else {
		space.insert(id, false)?
	};
	let replaced = table.insert((tid, slot as u64), file);
	drop(table);
	if let Some(old) = replaced.and_then(|f| f.cap_id) {
		if !space.iter().any(|(_, other, _)| other == old) {
			global_cap_store().lock().remove(old);
		}
	}
	Some(token(slot, space.get(slot)?.1))
}

pub fn insert_inode(tid: u64, inode: Arc<dyn INode>, rights: Rights) -> u64 {
	let ptr = Arc::as_ptr(&inode) as *const () as u64;
	let record = global_cap_store().lock().mint_root(
		CapabilityHandle::generate(),
		CapabilityType::Inode { ptr },
		rights | Rights::DUP,
		0,
	);
	install(
		tid,
		Arc::new(OpenFile {
			inode,
			offset: Arc::new(Mutex::new(0)),
			cap_id: Some(record.id),
		}),
		None,
	)
	.unwrap_or_else(|| {
		global_cap_store().lock().remove(record.id);
		crate::syscall::ERRNO_ENOMEM
	})
}

/* Run only after image preparation succeeds. Close through the normal path so
 * pipe endpoints, capability records and generations follow ordinary close. */
pub fn close_on_exec() {
	let task = task::scheduler::current_task_arc().expect("exec without current task");
	let (tid, space) = {
		let task = task.lock();
		(task.id.0, task.cspace.clone())
	};
	let count = space.lock().len();
	for slot in 0..count {
		if space.lock().cloexec(slot) {
			assert!(close(tid, slot as u64));
		}
	}
}

pub fn close(tid: u64, slot: u64) -> bool {
	let Some(task) = task::scheduler::current_task_arc() else {
		return false;
	};
	let space = task.lock().cspace.clone();
	let mut space = space.lock();
	let Some(file) = FD_TABLE.lock().remove(&(tid, slot)) else {
		return false;
	};
	space.remove(slot as usize);
	if let Some(id) = file.cap_id {
		if !space.iter().any(|(_, other, _)| other == id) {
			global_cap_store().lock().remove(id);
		}
	}
	true
}

pub fn seek(tid: u64, slot: u64, offset: usize) -> bool {
	get(tid, slot).is_some_and(|f| {
		*f.lock_offset() = offset;
		true
	})
}

pub fn dup(tid: u64, slot: u64) -> Option<u64> {
	install(tid, get(tid, slot)?, None)
}
pub fn dup2(tid: u64, slot: u64, dest: u64) -> Option<u64> {
	install(tid, get(tid, slot)?, Some(dest))
}

pub fn cleanup(task_id: u64) {
	let store = global_cap_store().lock();
	FD_TABLE.lock().retain(|&(tid, _), file| {
		if tid != task_id {
			return true;
		}
		if let Some(id) = file.cap_id {
			store.remove(id);
		}
		false
	});
}

/*
 * init_stdio - Insert fd 0/1/2 into the FD table for a task
 * @task_id: Target task ID
 * @cspace:  The target task's capability space
 *
 * Must be called before the task uses read()/write() on stdio fds.
 * Mints capabilities for stdin, stdout, and stderr so the task can
 * authorize I/O operations.
 *
 * The capability space is passed in rather than looked up: a spawned task
 * is not yet on any run queue when its stdio is set up, so a lookup by ID
 * finds nothing and the child starts with no stdio authority at all.
 */
pub fn init_stdio(task_id: u64, cspace: &Arc<spin::Mutex<capability::cspace::CapabilitySpace>>) {
	use crate::stdio::{StderrINode, StdinINode, StdoutINode};

	// Stdin — READ only
	let stdin_arc: Arc<dyn INode> = Arc::new(StdinINode);
	let stdin_cap = mint_stdio_cap(cspace, Arc::clone(&stdin_arc), capability::Rights::READ);

	// Stdout — WRITE only
	let stdout_arc: Arc<dyn INode> = Arc::new(StdoutINode);
	let stdout_cap = mint_stdio_cap(cspace, Arc::clone(&stdout_arc), capability::Rights::WRITE);

	// Stderr — WRITE only
	let stderr_arc: Arc<dyn INode> = Arc::new(StderrINode);
	let stderr_cap = mint_stdio_cap(cspace, Arc::clone(&stderr_arc), capability::Rights::WRITE);

	let mut table = FD_TABLE.lock();
	table.insert(
		(task_id, 0),
		Arc::new(OpenFile {
			inode: stdin_arc,
			offset: Arc::new(Mutex::new(0)),
			cap_id: stdin_cap,
		}),
	);
	table.insert(
		(task_id, 1),
		Arc::new(OpenFile {
			inode: stdout_arc,
			offset: Arc::new(Mutex::new(0)),
			cap_id: stdout_cap,
		}),
	);
	table.insert(
		(task_id, 2),
		Arc::new(OpenFile {
			inode: stderr_arc,
			offset: Arc::new(Mutex::new(0)),
			cap_id: stderr_cap,
		}),
	);
}

/*
 * mint_stdio_cap - Mint a well-known stdio capability into a task's C-space
 * @cspace: Space to insert into
 * @inode:  Inode the capability authorizes
 * @rights: Rights to grant
 *
 * The slot is whatever insert_with_generation picks (0, 1, 2 in call
 * order), with the generation userspace expects for stdio.
 */
fn mint_stdio_cap(
	cspace: &Arc<spin::Mutex<capability::cspace::CapabilitySpace>>,
	inode: Arc<dyn INode>,
	rights: capability::Rights,
) -> Option<capability::types::CapabilityId> {
	let ptr = Arc::as_ptr(&inode) as *const () as usize as u64;
	let cap_handle = capability::CapabilityHandle::generate();
	let record = capability::global_cap_store().lock().mint_root(
		cap_handle,
		capability::CapabilityType::Inode { ptr },
		rights,
		0,
	);
	let cap_id = record.id;
	cspace
		.lock()
		.insert_with_generation(cap_id, false, STDIO_GENERATION);
	Some(cap_id)
}

/* grant_inode - Keep the bootstrap descriptor and capability slot identical. */
pub fn grant_inode(
	task: &task::TaskCB,
	inode: Arc<dyn INode>,
	rights: capability::Rights,
) -> Result<(), &'static str> {
	let ptr = Arc::as_ptr(&inode) as *const () as usize as u64;
	let record = capability::global_cap_store().lock().mint_root(
		capability::CapabilityHandle::generate(),
		capability::CapabilityType::Inode { ptr },
		rights,
		0,
	);
	let slot = task
		.cspace
		.lock()
		.insert_with_generation(record.id, false, 1)
		.ok_or("bootstrap: full capability space")?;
	bind_grant(task.id.0, slot, inode, record.id);
	Ok(())
}

pub fn bind_grant(
	pid: u64,
	slot: usize,
	inode: Arc<dyn INode>,
	id: capability::types::CapabilityId,
) {
	FD_TABLE.lock().insert(
		(pid, slot as u64),
		Arc::new(OpenFile {
			inode,
			offset: Arc::new(Mutex::new(0)),
			cap_id: Some(id),
		}),
	);
}

/*
 * InheritedFd - One explicit non-stdio inheritance or close entry
 *
 * source == None closes child_slot. Otherwise the child gets a newly derived
 * capability and OpenFile sharing the inode and cursor reference.
 */
pub struct InheritedFd {
	pub child_slot: usize,
	pub source: Option<(Arc<OpenFile>, capability::CapabilityRecord)>,
	pub rights: capability::Rights,
	pub parent_generation: u32,
}

/* inherit_fds - Install explicit child descriptors before child publication. */
pub fn inherit_fds(
	child: &task::TaskCB,
	entries: &[InheritedFd],
) -> Result<alloc::vec::Vec<u64>, &'static str> {
	let mut tokens = alloc::vec::Vec::with_capacity(entries.len());
	let mut seen = alloc::vec::Vec::new();
	for entry in entries {
		if entry.child_slot >= 1024 || seen.contains(&entry.child_slot) {
			return Err("invalid descriptor slot");
		}
		seen.push(entry.child_slot);
		let Some((file, record)) = &entry.source else {
			/* Close entry: clear a default or inherited slot. */
			let mut space = child.cspace.lock();
			let old = space.get(entry.child_slot).map(|(id, _)| id);
			if let Some(old) = old {
				space.remove(entry.child_slot);
				if !space.iter().any(|(_, other, _)| other == old) {
					global_cap_store().lock().remove(old);
				}
			}
			FD_TABLE.lock().remove(&(child.id.0, entry.child_slot as u64));
			tokens.push(0);
			continue;
		};
		if entry.child_slot < 6 || entry.rights.0 == 0 {
			return Err("invalid descriptor slot or rights");
		}
		let store = global_cap_store().lock();
		let live = store.lookup(record.id).ok_or("stream closed")?;
		if live.revoked || live.is_expired(apic::timer::ticks()) {
			return Err("stream authority expired");
		}
		let derived = store
			.delegate(&live, entry.rights, 0)
			.map_err(|_| "stream rights")?;
		let mut space = child.cspace.lock();
		let Some((_slot, generation)) = space.insert_at_new_generation(
			entry.child_slot,
			derived.id,
			false,
			entry.parent_generation,
		) else {
			store.remove(derived.id);
			return Err("descriptor slot unavailable");
		};
		FD_TABLE.lock().insert(
			(child.id.0, entry.child_slot as u64),
			Arc::new(OpenFile {
				inode: file.inode.clone(),
				offset: file.offset.clone(),
				cap_id: Some(derived.id),
			}),
		);
		tokens.push(((generation as u64) << 32) | entry.child_slot as u64);
	}
	Ok(tokens)
}

/* inherit_stdio - Install an independently authorized child stream with the shared cursor. */
pub fn inherit_stdio(
	child: &task::TaskCB,
	streams: &[Option<(Arc<OpenFile>, capability::CapabilityRecord)>; 3],
) -> Result<(), &'static str> {
	for (slot, source) in streams.iter().enumerate() {
		let Some((file, record)) = source else {
			continue;
		};
		let rights = if slot == 0 {
			Rights::READ
		} else {
			Rights::WRITE
		};
		let mut space = child.cspace.lock();
		let old = space.get(slot).ok_or("missing stdio")?.0;
		let store = global_cap_store().lock();
		let live = store.lookup(record.id).ok_or("stream closed")?;
		if live.revoked || live.is_expired(apic::timer::ticks()) {
			return Err("stream authority expired");
		}
		let derived = store
			.delegate(&live, rights, 0)
			.map_err(|_| "stream rights")?;
		space.remove(slot);
		if space.insert_with_generation(derived.id, false, STDIO_GENERATION) != Some(slot) {
			store.remove(derived.id);
			return Err("stdio slot unavailable");
		}
		FD_TABLE.lock().insert(
			(child.id.0, slot as u64),
			Arc::new(OpenFile {
				inode: file.inode.clone(),
				offset: file.offset.clone(),
				cap_id: Some(derived.id),
			}),
		);
		store.remove(old);
	}
	Ok(())
}

/* Selected non-stdio inheritance preserves cursors and creates new attenuated records. */
pub struct InheritedFile {
	pub slot: usize,
	pub file: Arc<OpenFile>,
	pub record: capability::CapabilityRecord,
	pub rights: Rights,
}

pub fn inherit_files(child: &task::TaskCB, files: &[InheritedFile]) -> Result<(), &'static str> {
	let mut space = child.cspace.lock();
	let store = global_cap_store().lock();
	for mapping in files {
		let live = store.lookup(mapping.record.id).ok_or("descriptor closed")?;
		if live.revoked || live.is_expired(apic::timer::ticks()) {
			return Err("descriptor authority expired");
		}
		let derived = store
			.delegate(&live, mapping.rights, 0)
			.map_err(|_| "descriptor rights")?;
		if space.insert_initial_at(mapping.slot, derived.id).is_none() {
			store.remove(derived.id);
			return Err("descriptor target unavailable");
		}
		FD_TABLE.lock().insert(
			(child.id.0, mapping.slot as u64),
			Arc::new(OpenFile {
				inode: mapping.file.inode.clone(),
				offset: mapping.file.offset.clone(),
				cap_id: Some(derived.id),
			}),
		);
	}
	Ok(())
}

/* Install an independently derived fork descriptor with the same slot and cursor. */
pub fn inherit_fork_file(
	parent: &task::TaskCB,
	child: &task::TaskCB,
	reference: capability::CapabilityRef,
	rights: Rights,
) -> Result<(), &'static str> {
	let id = parent.cspace.lock().resolve(reference).map_err(|_| "stale fork grant")?;
	let file = get(parent.id.0, reference.slot() as u64).ok_or("missing fork file")?;
	if file.cap_id != Some(id) { return Err("fork file identity"); }
	let mut space = child.cspace.lock();
	let store = global_cap_store().lock();
	let record = store.delegate_checked(id, rights, 0, apic::timer::ticks()).map_err(|_| "fork rights")?;
	if space.install_fork(reference, record.id).is_none() {
		store.remove(record.id);
		return Err("duplicate fork grant");
	}
	FD_TABLE.lock().insert((child.id.0, reference.slot() as u64), Arc::new(OpenFile {
		inode: file.inode.clone(), offset: file.offset.clone(), cap_id: Some(record.id),
	}));
	Ok(())
}
