/*
 * lib.rs - Device drivers subsystem
 *
 * Provides hardware device drivers including:
 * - Console device for VFS
 * - PCI bus enumeration and configuration
 * - VirtIO block device driver
 */

#![feature(abi_x86_interrupt)]
#![no_std]
extern crate alloc;
use core::sync::atomic::{AtomicUsize, Ordering};

/* Unconfirmed completions stay outstanding while DMA ownership is uncertain. */
static OUTSTANDING: AtomicUsize = AtomicUsize::new(0);

pub fn outstanding_commands() -> usize {
	OUTSTANDING.load(Ordering::Relaxed)
}

fn submitted() {
	OUTSTANDING.fetch_add(1, Ordering::Relaxed);
}

fn completed() {
	OUTSTANDING.fetch_sub(1, Ordering::Relaxed);
}

pub mod block;
pub mod console;
pub mod iwl;
pub mod nvme;
pub mod pci;
pub mod virtio;
pub mod virtqueue;
pub mod xhci;
