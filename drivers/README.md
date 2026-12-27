# Hardware drivers crate

> Current implementation: Serix v0.1.0 · 2026-12-19 · `dev`

PCI enumeration discovers hardware. VirtIO-blk, polled NVMe and polled xHCI with boot-protocol USB HID keyboard are operational drivers. The driver stack runs in Ring 0.

| Module | APIs and purpose |
|---|---|
| `pci.rs` | `enumerate_pci`, `PciDevice::class`, `bar_info`, `msix_info`, config reads, bus-master enable and capability traversal |
| `virtio.rs` | `VirtioBlock::init` negotiates device before queue allocation; `setup_queues` completes it, indexed global table `store_global`, `virtio_blk_at`, `device_count`, `read_sector`, `write_sector`, `capacity` |
| `virtqueue.rs` | DMA-safe `allocate`, descriptor chains `push_chain`, completed elements `pop_used`, `free_chain` |
| `nvme.rs` | Polled NVMe controller initialization, admin/I/O queues, namespace identify, 512/4096-byte LBA read/write, bounded completion and quarantine |
| `xhci.rs` | Polled xHCI controller setup, command/event and transfer rings, root-port enumeration, hotplug and boot-protocol HID keyboard reports |
| `block.rs`, `console.rs` | Device-facing inode wrappers |

Up to eight VirtIO devices receive vectors 34–41 and ISR status addresses. The development driver polls each device’s used ring with bounded polling and request ID validation; a timed-out or mismatched device is quarantined with its DMA allocation retained. IRQ acknowledgment remains shared for potentially shared interrupt lines. Concurrent multi-disk testing and failed initialization handling remain follow-up work. DMA uses physical addresses derived through HHDM; discovered DMAR metadata does not yet implement IOMMU isolation or interrupt remapping.

NVMe and xHCI use owned contiguous DMA regions from `memory::dma`. NVMe controllers are exposed as `/dev/nvme0n1` with GPT partitions `/dev/nvme0n1pN`. An optional data partition mounts at `/mnt` only when `serix.data=/dev/...` is set on the Limine command line. QEMU checks cover NVMe read/write/readback and shutdown, simultaneous VirtIO + NVMe selection, invalid GPT rejection, backup GPT recovery and `e2fsck`; xHCI checks cover typing with PS/2 absent and disconnect/reconnect hotplug. External hubs, other HID classes and physical hardware remain to qualify.

`kernel/src/init/drivers.rs` validates PCI inventory and transfers page-allocation resources before queue setup. `kernel/src/init/filesystem.rs` exposes block and partition nodes, including the read-only Limine live module independent of VirtIO. `make iso data` and the userland smoke matrix test optional storage. `make gptdisk` generates another fixture. See [phase 7 testing](../docs/PLATFORM_TESTING.md) and [filesystem contract](../fs/README.md).
