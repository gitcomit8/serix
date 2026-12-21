# Hardware drivers crate

> Current implementation: Serix v0.1.0 · 2026-12-19 · `dev`

PCI enumeration discovers hardware; VirtIO-blk is the operational storage driver for QEMU. NVMe is device-class inventory only. Native xHCI supports firmware ownership handoff, controller/port initialization and polled HID boot keyboard input for directly attached USB 2.x devices. The driver stack still runs in Ring 0.

| Module | APIs and purpose |
|---|---|
| `pci.rs` | `enumerate_pci`, `PciDevice::class`, `bar_info`, `msix_info`, config reads, bus-master enable and capability traversal |
| `virtio.rs` | `VirtioBlock::init` negotiates device before queue allocation; `setup_queues` completes it, indexed global table `store_global`, `virtio_blk_at`, `device_count`, `read_sector`, `write_sector`, `capacity` |
| `virtqueue.rs` | DMA-safe `allocate`, descriptor chains `push_chain`, completed elements `pop_used`, `free_chain` |
| `block.rs`, `console.rs` | Device-facing inode wrappers |

Up to eight VirtIO devices receive vectors 34–41 and ISR status addresses. The development driver polls each device’s used ring with bounded polling and request ID validation; a timed-out or mismatched device is quarantined with its DMA allocation retained. IRQ acknowledgment remains shared for potentially shared interrupt lines. Concurrent multi-disk testing and failed initialization handling remain follow-up work. DMA uses physical addresses derived through HHDM; discovered DMAR metadata does not yet implement IOMMU isolation or interrupt remapping.

`kernel/src/init/drivers.rs` validates PCI inventory and transfers page-allocation resources before queue setup. `kernel/src/init/filesystem.rs` exposes block and partition nodes, including the read-only Limine live module independent of VirtIO. `make iso data` and the userland smoke matrix test optional storage. `make gptdisk` generates another fixture. See [phase 7 testing](../docs/PHASE_7_TESTING.md) and [filesystem contract](../fs/README.md).
