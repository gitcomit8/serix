# Serix Development Roadmap

Serix aims to support a full day of development on one x86_64 laptop. The first practical
test is to boot, get online, clone the Serix repository, edit it, build and test it, and boot
the resulting image with the working tree intact. A general-purpose desktop also needs a
browser, accessible applications, a wider hardware range and maintained security updates.

The current release is **v0.1.0 Live Userspace CLI**. The eight milestones below describe
development goals. Each has an acceptance test. Record the tested revision, environment,
commands, results and known failures before marking a milestone complete.

## Where to start

The development branch supports fork, exec, shared-address-space clone and join, and
timer-based sleep. Init starts services under `/system/services` and supervises the external
rsh shell. On a compatible named data volume, init provisions persistent home directories
and clears temporary files on startup. See the [filesystem hierarchy](FHS.md).


**Milestone 1 passed for the QEMU storage profile on 2026-12-28.**
Fresh transactional data images are the supported crash-safe write profile.
The qualification results and commands appear below.

Work on the application runtime and Ethernet can proceed in parallel. Choose the reference
laptop and a small list of daily applications early. Investigate browser memory, graphics
and IPC requirements before fixing those interfaces. Prioritize native applications and
source ports. Evaluate Linux binary compatibility against specific applications in milestone 8.

## 1. Trust the disk

**Starting point.** Polled NVMe supports 512-byte and 4 KiB LBAs. QEMU has exercised
readback across reboot, simultaneous VirtIO and NVMe, GPT bounds and backup recovery.
Linux-created ext4 fixtures exercise indexed lookup, paged listing and
[bounded JBD2 replay](../ext4d/README.md#recovery-on-the-optional-data-partition).
Journaled data mounts read-only after recovery. Journal-free data remains writable.

- Test timeout isolation, failed flushes and retries. Expose durable synchronization to applications.
- Add crash-safe metadata writes, deep extent truncation and broader malformed-image tests.
  Exercise creates, links, renames, unlinks and directory updates under low space.
- Provide backup, restore and offline repair tools. Keep all destructive tests on private copies.

**Pass when** each injected interruption recovers to a permitted transaction boundary,
the second disk stays usable, and Linux tools confirm contents and consistency on
unmounted copies. Record every repair and repeat the mount to prove recovery is idempotent.

### Qualification record, 2026-12-28

Tested on `dev` through `33a3f26`, using QEMU 11.0.3, Q35/TCG, CPU max,
four vCPUs, 4 GiB RAM and e2fsprogs 1.47.4. Tests used private disk copies.
The grants-test init exercised METADATA authority. Both ISOs used the existing
external rsh binary. These results cover emulated storage.

| Test | Observed result |
| --- | --- |
| NVMe fault matrix | All 14 runs passed. Two independent controllers, 512 and 4096 byte LBAs. Held read CID 2 timed out at 2,000,175 and 2,000,086 microseconds respectively. The peer remained usable, the late completion returned status 0 into retained DMA, and changed peer bytes survived reboot. Controls, retries, exhausted reads, write errors and failed flushes passed. |
| Metadata interruption | Nine transactions spanning create, write, link, rename, unlink, mkdir and rmdir. Two captured cuts per transaction, immediately after commit and during checkpoint. All 18 recovered ext4 regions matched the uninterrupted image byte for byte. Each passed offline e2fsck and a second recovery boot. |
| Application durability | A writable descriptor passed FSYNC; data survived reboot. Truncate and separate write requests recovered at their individual boundaries. |
| Space pressure | With three filesystem blocks free, create, write, link, failed and successful rename, unlink, mkdir and rmdir completed as expected. After two boots the free count was unchanged and e2fsck passed. |
| Extent trees | Truncated a 420-extent sparse file with two external tree levels. Guest readback and e2fsck passed across reboot. Invalid depth, zero length and duplicate physical references left the damaged partitions byte-identical. |
| Malformed redo | Excess record count, bad checksum, reserved and out-of-range targets, duplicate targets and invalid filesystem geometry each refused the mount twice without changing the image. |
| Backup, restore and repair | Linux-checked offline copies booted after restore. The repair fixture deliberately set the superblock free count to zero. e2fsck repaired the copy, the source stayed byte-identical, and the repaired filesystem passed guest I/O and subsequent offline checks. |
| Journal compatibility | Linux internal-journal fixtures at 1, 2 and 4 KiB passed the guest replay suite, including interrupted recovery and malformed-log refusal. Recovered journaled data mounts read-only. |

To reproduce, save the test ISO before rebuilding the normal ISO:

```sh
SERIX_TEST_GRANTS=1 make iso data
cp serix.iso /tmp/serix-grants.iso
python3 scripts/low-space-smoke.py
make iso
python3 scripts/metadata-crash-smoke.py /tmp/serix-grants.iso serix.iso
python3 scripts/redo-smoke.py
python3 scripts/redo-malformed-smoke.py
python3 scripts/extent-smoke.py
python3 scripts/journal-smoke.py --guest
python3 scripts/nvme-smoke.py
```

The NVMe harness prints the directory containing serial logs, including clean
controls. The writable profile uses a bounded partition-tail log and ordered
durable sector writes. Unmarked legacy data images retain their prior write
semantics. Rename supports an unused destination within one directory. See
[transactional data partitions](../ext4d/README.md#transactional-data-partitions).

## 2. Qualify one laptop

Select one model and record its firmware, storage, GPU and input devices. Extend the
existing xHCI boot keyboard path to cover hubs, pointer input and reconnection. Verify
the display, battery reporting, shutdown and reboot. Add an installer, bootable fallback
and rollback for failed upgrades. Preserve the read-only live image as a recovery path.

**Pass when** a USB installation boots independently on that laptop, an upgrade succeeds,
and a deliberately broken update can be rolled back without losing the user's files.
Publish the firmware settings and test results alongside the QEMU coverage.

## 3. Keep the kernel reliable under load

- Account for shared frames, stack mappings, address-space teardown and TLB invalidations.
  Exercise cross-CPU wakeups, migration, preemption and process lookup.
- Bound blocking IPC and device requests. Reclaim ports, mappings, descriptors and child
  resources after failed launches, forced exits and daemon restarts.
- Track free frames, handles, pending I/O and service restarts across sustained workloads.

**Pass when** an overnight multicore run combines builds, filesystem traffic, memory
pressure and service failures without hangs or data loss. After cleanup, resource counts
must return to documented bounds and other users must still be able to launch programs.

## 4. Make applications portable

Build on explicit descriptor inheritance, pipes, redirection and the [native ABI](KERNEL_API.md).
Add terminal control, job control, signals, process replacement, threads, TLS, shared mappings
and dynamic linking as ports require them. Define close-on-exec and authority delegation
before exposing process cloning. Implement a POSIX library over native capabilities and
port a shell, editor, build tools and their tests.

**Pass when** a user can interrupt a foreground pipeline, resume a job, edit source and
build a real project entirely in Serix. Failed launches must preserve parent handles,
and children must receive only the rights granted to them.

## 5. Get online and isolate users

Bring up Ethernet first. Implement packet I/O, sockets, DHCP, DNS, TCP/UDP, clock sync,
TLS, SSH and Git. Add Wi-Fi for the reference laptop. Define login, user identities,
private homes, network capabilities, credential storage and signed update verification.
Connect signed updates to the rollback path from milestone 2.

**Pass when** two unprivileged users can log in, clone over HTTPS or SSH and keep their
private files and credentials separate. Reject a tampered update, install a valid update
and recover from a dropped network connection.

## 6. Self-host Serix

Port the compiler, linker, debugger, package manager and Rust toolchain required by the
workspace. Package the bootloader and filesystem tools used to construct the installation
image. Pin dependencies, document the bootstrap chain and preserve a known-good boot entry.

**Pass when** Serix can clone a clean checkout, build the complete system inside the guest,
boot that build and run its regression suite. Compare repeated clean builds and account
for any differences. Record the tool versions and image hashes.

## 7. Deliver a daily-use desktop

Build accelerated graphics, shared display buffers, a compositor, window management,
fonts, text input, clipboard, audio and suspend/resume. Port a terminal, file manager
and browser. Test application isolation and recovery from a compositor failure.

**Pass when** the reference laptop completes a workday of browsing, editing, builds,
audio and repeated sleep/wake cycles with working input, network and saved files.

## 8. Broaden compatibility

Expand the tested device and application matrix. Add accessibility, localization,
security maintenance and upgrade support across releases. Prioritize Linux compatibility
by measuring which applications need binary support, then test each supported interface
against its documented behavior and Serix capability rules.

**Pass when** users can consult a published matrix of hardware, applications and known
limitations. Every supported release needs reproducible installation, upgrade, rollback
and security-update results, plus a published maintenance period.

## What the current tests establish

The journal matrix uses Linux-created images with 1, 2 and 4 KiB blocks. Each image booted
twice in QEMU. The shell read the committed file and listed each of 60 indexed entries
exactly once per boot. Two more guests retained the old contents after a missing commit
or a committed revoke. A ninth guest rejected corrupt metadata and booted the live shell
with the test partition unchanged.

Host checks compared file contents and directory entries with Linux journal recovery.
Separate unmounted copies completed all five `e2fsck` passes without repairs. The harness
also exercises interrupted writes, malformed records, ring wrap and checksum failures.
These results cover the [documented ext4 subset](../ext4d/README.md#recovery-on-the-optional-data-partition).
Physical power-loss behavior remains open.

## How to verify progress

Run these commands from the repository root with the [build prerequisites](../README.md#build-and-run)
and Linux e2fsprogs installed. The journal harness uses disposable images and runs the
fixture-dependent host integration test explicitly.

```sh
cargo test -p fs --target x86_64-unknown-linux-gnu
make iso data
scripts/boot-smoke.sh serix.iso boot-smoke.log 120
python3 scripts/userland-smoke.py
python3 scripts/journal-smoke.py --guest
```

See the [documentation index](README.md), [architecture](ARCHITECTURE.md),
[userland contracts](USERLAND.md) and [changelog](../CHANGELOG.md) for implementation
details and release history. The original [vision](../VISION.md) provides historical context.

## Release and development evidence

- [v0.0.9](https://github.com/gitcomit8/serix/releases/tag/v0.0.9) introduced the portable ISO and modern hardware APIC boot fix. A physical laptop reached Ring 3 `rsh`.
- [v0.1.0](https://github.com/gitcomit8/serix/releases/tag/v0.1.0) completes the bounded process lifecycle for the live CLI. Both GitHub Actions feature checks and the tagged ISO release completed successfully.
- QEMU BIOS and UEFI (OVMF) boot into rsh, optional ext4 data read/write, read-only root, capability denials, corrupted bootstrap recovery, shell crash/restart, and daemon failure/orphan cleanup passed. The 50-launch frame counts were constant at 63,541 with one CPU and 63,537 with four CPUs. Fifteen host capability, ulib and rsh tests passed. Physical validation of this exact v0.1.0 ISO remains outstanding.

## Live userspace reference (B1–B13)

| ID | Deliverable | Status and boundary |
|---|---|---|
| B1 | Multi-device block layer | Up to eight VirtIO devices, indexed table and IRQ vectors. Concurrent completion flag remains shared. |
| B2 | GPT partitions | Primary/backup CRC and bounded partition I/O, overlap rejection and preserved numbering. Read-only backup recovery for damaged primary metadata; repair/write-back remains pending. |
| B3 | Mount syscall | Init replaces bootstrap root with read-only ext4 and optional data mount. Returning independent mount capabilities remains pending. |
| B4 | ISO payload discovery | Validated marker and ELF bootstrap, retry/recovery path. |
| B5 | Init orchestration | One normal kernel spawn; init starts daemons, loads policy, mounts and supervises rsh. Ext4d failure enters recovery; general restart policy pending. |
| B6 | Hardlinked core utilities | QEMU verified image hardlinks, runtime link creation on writable data and reclamation at the final unlink. |
| B7 | Opaque file/directory handles | Generation tokens and directory-relative lookup verified. |
| B8 | Spawn args | Copied argv/envp and invoked-name dispatch. |
| B9 | Descriptor inheritance | Explicit standard-stream and general non-stdio inheritance, close and rollback semantics, pipelines and redirection implemented and QEMU-tested. Deep ext4 extent truncation remains open. |
| B10 | Authorization | Central table, scoped executable grants, stale/denied syscall tests. |
| B11 | Native ulib and rsh | In-tree shell and separate static utilities built against matching ABI. |
| B12 | Process teardown | Reclaim inactive PML4/user frames, recycle stacks, failed spawn and orphan cleanup. Fixed 65,536-frame pool, shared-frame accounting pending. |
| B13 | Processor state | Eager x87/SSE FXSAVE/FXRSTOR in each CPUContext, tested with distinct user patterns in prior validation. AVX/XSAVE and general migration pending. |

## Engineering requirements across milestones

Keep the boot image read-only. Preserve the recovery shell, check capability generations and
rights before side effects, and test failure paths for every new syscall. Reclaim address
spaces only after every CPU has stopped using them. Use disposable disks for fault tests
and qualify physical hardware separately. Record results in the [changelog](../CHANGELOG.md).