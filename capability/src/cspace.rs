/*
 * CapabilitySpace — per-task capability slot table
 *
 * Maps slot indices to (CapabilityId, generation) pairs. Each slot has
 * an optional close-on-exec flag. Generation counters detect stale handles
 * when slots are reused.
 */

use crate::types::CapabilityId;
use alloc::vec::Vec;
use core::cell::Cell;

/// Maximum number of capability slots per task.
/// Large enough for typical workloads; grows dynamically beyond this.
const INITIAL_CAPACITY: usize = 64;

/* ------------------------------------------------------------------ */
/*  CapabilityRef — syscall-safe C-space reference                    */
/* ------------------------------------------------------------------ */

/// A reference to a capability slot supplied at a syscall boundary.
///
/// Slot indices are only names within one C-space. The generation is part of
/// the name: accepting the slot alone would let a closed reference become
/// valid again if the slot were reused. 128-bit handles are reserved for
/// explicit capability-transfer protocols, not ordinary syscalls.
#[repr(C)]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct CapabilityRef {
	slot: usize,
	generation: u32,
}

impl CapabilityRef {
	/// Decode the two scalar words in the syscall ABI. This does not grant
	/// authority; `validate` still compares this with the live C-space slot.
	pub const fn from_syscall(slot: usize, generation: u32) -> Self {
		Self { slot, generation }
	}

	pub const fn slot(self) -> usize {
		self.slot
	}
	pub const fn generation(self) -> u32 {
		self.generation
	}
}

/// A single slot in the capability space.
#[derive(Clone, Debug)]
struct Slot {
	/// Internal capability ID (None = empty slot)
	cap_id: Option<CapabilityId>,
	/// Generation — incremented on each insert, checked on validate
	generation: u32,
	/// Close this slot on execve
	close_on_exec: bool,
}

/* ------------------------------------------------------------------ */
/*  CapabilitySpace — per-task cspace                                   */
/* ------------------------------------------------------------------ */

/// Per-task capability space. Manages slot allocation, generation
/// counters, and close-on-exec cleanup.
///
/// Thread-safe via interior mutability (Cell) for single-threaded task
/// context, or wrap in an external Mutex for cross-thread access.
#[derive(Clone, Debug)]
pub struct CapabilitySpace {
	/// Slot table
	slots: Vec<Slot>,
	/// Next generation counter (monotonically increasing)
	next_generation: Cell<u32>,
}

impl CapabilitySpace {
	/*
	 * new - Create an empty capability space
	 */
	pub fn new() -> Self {
		CapabilitySpace {
			slots: Vec::with_capacity(INITIAL_CAPACITY),
			next_generation: Cell::new(2), // generation 1 is reserved for bootstrap grants
		}
	}

	/* Preserve namespace shape and generation history while granting no authority. */
	pub fn fork_empty(&self) -> Self {
		let mut child = self.clone();
		for slot in &mut child.slots {
			slot.cap_id = None;
		}
		child
	}

	/* Populate an explicitly selected slot in a fresh fork namespace. */
	pub fn install_fork(&mut self, reference: CapabilityRef, id: CapabilityId) -> Option<()> {
		let slot = self.slots.get_mut(reference.slot())?;
		if slot.cap_id.is_some() || slot.generation != reference.generation() {
			return None;
		}
		slot.cap_id = Some(id);
		Some(())
	}

	/*
	 * insert_with_generation - Place a capability with a fixed generation
	 *
	 * The well-known stdio slots carry a published generation: ulib's
	 * STDIN_CAP/STDOUT_CAP/STDERR_CAP are (0, 1), (1, 1), (2, 1). The
	 * normal insert() counter would give the three slots generations 1, 2
	 * and 3, so every stdout/stderr write would fail the generation check.
	 *
	 * The caller chooses the generation for slots that are never reused
	 * within a task's lifetime.
	 */
	pub fn insert_with_generation(
		&mut self,
		cap_id: CapabilityId,
		close_on_exec: bool,
		generation: u32,
	) -> Option<usize> {
		let slots = &mut self.slots;
		for (i, slot) in slots.iter_mut().enumerate() {
			if slot.cap_id.is_none() {
				slot.cap_id = Some(cap_id);
				slot.generation = generation;
				slot.close_on_exec = close_on_exec;
				return Some(i);
			}
		}

		let slot_idx = slots.len();
		slots.push(Slot {
			cap_id: Some(cap_id),
			generation,
			close_on_exec,
		});
		Some(slot_idx)
	}

	/* Initial explicit mappings reserve slots without changing existing authority. */
	pub fn insert_initial_at(&mut self, index: usize, id: CapabilityId) -> Option<()> {
		if !(8..64).contains(&index)
			|| self
				.slots
				.get(index)
				.is_some_and(|slot| slot.generation != 0)
		{
			return None;
		}
		self.slots
			.resize_with(self.slots.len().max(index + 1), || Slot {
				cap_id: None,
				generation: 0,
				close_on_exec: false,
			});
		self.slots[index] = Slot {
			cap_id: Some(id),
			generation: 1,
			close_on_exec: false,
		};
		Some(())
	}

	/*
	 * insert_at_new_generation - Place a capability at an exact empty slot
	 * with a fresh generation so a parent token cannot validate by slot match.
	 */
	pub fn insert_at_new_generation(
		&mut self,
		slot_index: usize,
		cap_id: CapabilityId,
		close_on_exec: bool,
		avoid_generation: u32,
	) -> Option<(usize, u32)> {
		if slot_index >= 1024 || self.next_generation.get() >= 0x7fff_fffe {
			return None;
		}
		while self.slots.len() <= slot_index {
			self.slots.push(Slot {
				cap_id: None,
				generation: 0,
				close_on_exec: false,
			});
		}
		let slot = &mut self.slots[slot_index];
		if slot.cap_id.is_some() {
			return None;
		}
		let mut generation = self.next_generation.get();
		if generation == avoid_generation {
			generation += 1;
		}
		*slot = Slot {
			cap_id: Some(cap_id),
			generation,
			close_on_exec,
		};
		self.next_generation.set(generation + 1);
		Some((slot_index, generation))
	}

	/*
	 * insert - Place a capability into the next available slot
	 *
	 * Returns the slot index, or None if the capability should not be
	 * placed (e.g., delegation depth exceeded).
	 */
	pub fn insert(&mut self, cap_id: CapabilityId, close_on_exec: bool) -> Option<usize> {
		if self.next_generation.get() >= 0x7fff_ffff {
			return None;
		}
		// Find first empty slot
		let slots = &mut self.slots;
		for (i, slot) in slots.iter_mut().enumerate() {
			if slot.cap_id.is_none() {
				let generation = self.next_generation.get();
				slot.cap_id = Some(cap_id);
				slot.generation = generation;
				slot.close_on_exec = close_on_exec;
				self.next_generation.set(generation + 1);
				return Some(i);
			}
		}

		// No empty slot — grow
		let slot_idx = slots.len();
		slots.push(Slot {
			cap_id: Some(cap_id),
			generation: self.next_generation.get(),
			close_on_exec,
		});
		self.next_generation.set(self.next_generation.get() + 1);
		Some(slot_idx)
	}

	/*
	 * get - Look up a capability by slot index
	 *
	 * Returns (CapabilityId, generation) if the slot is occupied,
	 * None if empty. Does NOT check validity (revocation/expiry) —
	 * that's validate()'s job.
	 */
	pub fn get(&self, slot: usize) -> Option<(CapabilityId, u32)> {
		self.slots
			.get(slot)
			.and_then(|s| s.cap_id.map(|id| (id, s.generation)))
	}

	/// reference - Return the current syscall reference for an occupied slot.
	pub fn reference(&self, slot: usize) -> Option<CapabilityRef> {
		self.get(slot)
			.map(|(_, generation)| CapabilityRef { slot, generation })
	}

	/// resolve - Look up a supplied reference and reject stale generations.
	pub fn resolve(
		&self,
		reference: CapabilityRef,
	) -> Result<CapabilityId, crate::CapabilityError> {
		let (cap_id, live_generation) = self
			.get(reference.slot)
			.ok_or(crate::CapabilityError::BadHandle)?;
		if live_generation != reference.generation {
			return Err(crate::CapabilityError::StaleGeneration);
		}
		Ok(cap_id)
	}

	/* replace - Rotate the generation of a live dup2 destination. */
	pub fn replace(&mut self, index: usize, id: CapabilityId) -> Option<u32> {
		let generation = self.next_generation.get();
		if generation >= 0x7fff_ffff {
			return None;
		}
		let slot = self.slots.get_mut(index)?;
		slot.cap_id?;
		self.next_generation.set(generation + 1);
		*slot = Slot {
			cap_id: Some(id),
			generation,
			close_on_exec: false,
		};
		Some(generation)
	}

	/*
	 * remove - Remove a capability from a slot
	 */
	pub fn remove(&mut self, slot: usize) {
		if let Some(s) = self.slots.get_mut(slot) {
			s.cap_id = None;
			/* A closed slot must never validate after it is reused. */
			s.generation = self.next_generation.get();
			self.next_generation
				.set(s.generation.saturating_add(1));
			s.close_on_exec = false;
		}
	}

	/*
	 * duplicate - Copy a capability into a new slot (same authority)
	 *
	 * Returns the new slot index.
	 */
	pub fn duplicate(&mut self, source_slot: usize, close_on_exec: bool) -> Option<usize> {
		let (cap_id, _) = self.get(source_slot)?;
		self.insert(cap_id, close_on_exec)
	}

	/* Change only the named live descriptor. Fork copies slot flags by value. */
	pub fn set_cloexec(&mut self, reference: CapabilityRef, enabled: bool) -> bool {
		if self.resolve(reference).is_err() {
			return false;
		}
		self.slots[reference.slot()].close_on_exec = enabled;
		true
	}

	pub fn cloexec(&self, index: usize) -> bool {
		self.slots.get(index).is_some_and(|s| s.cap_id.is_some() && s.close_on_exec)
	}

	/*
	 * close_on_exec — Close all slots marked close_on_exec
	 *
	 * Called during execve. Removes the slot and clears the flag.
	 */
	pub fn close_on_exec(&mut self) {
		for slot in 0..self.slots.len() {
			if self.slots[slot].close_on_exec {
				self.remove(slot);
			}
		}
	}

	/*
	 * iter — Iterate over all occupied slots
	 *
	 * Yields (slot_index, CapabilityId, generation).
	 */
	pub fn iter(&self) -> impl Iterator<Item = (usize, CapabilityId, u32)> + '_ {
		self.slots
			.iter()
			.enumerate()
			.filter_map(|(i, s)| s.cap_id.map(|id| (i, id, s.generation)))
	}

	/*
	 * len — Number of slots (including empty)
	 */
	pub fn len(&self) -> usize {
		self.slots.len()
	}

	/*
	 * is_empty — True if no slots allocated
	 */
	pub fn is_empty(&self) -> bool {
		self.slots.is_empty()
	}
}

impl Default for CapabilitySpace {
	fn default() -> Self {
		Self::new()
	}
}
