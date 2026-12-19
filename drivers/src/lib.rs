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
pub mod block;
pub mod console;
pub mod nvme;
pub mod pci;
pub mod virtio;
pub mod virtqueue;
pub mod xhci;
