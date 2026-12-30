# Serix Development Roadmap

Serix aims to support a full day of development on one x86_64 laptop. The first practical
test is to boot, get online, clone the Serix repository, edit it, build and test it, and boot
the resulting image with the working tree intact. A general-purpose desktop also needs a
browser, accessible applications, a wider hardware range and maintained security updates.

The current release is **v0.1.0 Live Userspace CLI**. The eight milestones below describe
development goals. Each numbered checkbox is a smaller milestone with an observable result.
Checked items apply only to the recorded environment. Open items need evidence for the
full check, even where parts already work. Each phase ends with an acceptance test.
Record the tested revision, environment, commands, results and known failures before
marking a milestone complete.

## Where to start

The development branch supports fork, exec, shared-address-space clone and join, and
timer-based sleep. Init starts services under `/system/services` and supervises the external
rsh shell. On a compatible named data volume, init provisions persistent home directories
and clears temporary files on startup. See the [filesystem hierarchy](FHS.md).

**Milestone 1 passed for the QEMU storage profile on 2026-12-28.**
Fresh transactional data images are the supported crash-safe write profile.
The qualification results and commands appear below.

The reference laptop is a Galaxy Book5 with a Core Ultra 5 225U and 16 GB RAM.
Its Intel BZ controller reports 8086:7740, subsystem 8086:6074, revision 00.
Investigate browser memory, graphics and IPC requirements before fixing those interfaces.
Prioritize native applications and source ports. Evaluate Linux binary compatibility
against specific applications in milestone 8.

[Galaxy Book5 hardware test guide](HARDWARE_TEST_GUIDE.md) · [M1–M5 results sheet](HARDWARE_RESULTS.csv)

## 1. Trust the disk

**Starting point.** Polled NVMe supports 512-byte and 4 KiB LBAs. QEMU has exercised
readback across reboot, simultaneous VirtIO and NVMe, GPT bounds and backup recovery.
Linux-created ext4 fixtures exercise indexed lookup, paged listing and
[bounded JBD2 replay](../ext4d/README.md#recovery-on-the-optional-data-partition).
Journaled data mounts read-only after recovery. Journal-free data remains writable.

- [x] **1.1** Keep the second NVMe controller usable through timeouts, retries and failed flushes.
- [x] **1.2** Verify that application FSYNC preserves written bytes across reboot.
- [x] **1.3** Compare interrupted metadata transactions with clean runs and repeat recovery.
- [x] **1.4** Check directory and file operations with only three filesystem blocks free.
- [x] **1.5** Truncate a deep extent tree and reject corrupt trees without writing.
- [x] **1.6** Reject malformed redo records twice with the image unchanged.
- [x] **1.7** Restore a backup and repair a damaged copy while preserving the original.
- [x] **1.8** Replay Linux journals at 1, 2 and 4 KiB and mount recovered data read-only.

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

The Galaxy Book5 is the reference candidate. Ayaan may test the current system first.
Both paths still need an exact model and hardware inventory.

Select one model and record its firmware, storage, GPU and input devices. Extend the
existing xHCI boot keyboard path to cover hubs, pointer input and reconnection. Verify
the display, battery reporting, shutdown and reboot. Add an installer, bootable fallback
and rollback for failed upgrades. Preserve the read-only live image as a recovery path.

- [ ] **2.1** Publish one laptop’s model, firmware settings and device inventory.
- [ ] **2.2** Boot the live USB and record display output and keyboard input.
- [ ] **2.3** Type through a USB hub, unplug the keyboard and resume typing after reconnect.
- [ ] **2.4** Check pointer motion and clicks before and after reconnect.
- [ ] **2.5** Compare battery readings on AC power and after unplugging.
- [ ] **2.6** Verify shutdown and cold boot, then request a reboot from Serix.
- [ ] **2.7** Install from USB to a spare disk and boot with the USB removed.
- [ ] **2.8** Boot the fallback entry and confirm the live recovery image still works.
- [ ] **2.9** Upgrade successfully and compare home file hashes before and after.
- [ ] **2.10** Roll back a broken upgrade and verify the same hashes.

**Pass when** a USB installation boots independently on that laptop, an upgrade succeeds,
and a deliberately broken update can be rolled back without losing the user's files.
Publish the firmware settings and test results alongside the QEMU coverage.

## 3. Keep the kernel reliable under load

- Account for shared frames, stack mappings, address-space teardown and TLB invalidations.
  Exercise cross-CPU wakeups, migration, preemption and process lookup.
- Bound blocking IPC and device requests. Reclaim ports, mappings, descriptors and child
  resources after failed launches, forced exits and daemon restarts.
- Track free frames, handles, pending I/O and service restarts across sustained workloads.

**Scope of checked items.** The checks below passed for the QEMU cases recorded here.
The overnight workload depends on later build tools and remains deferred.

- [x] **3.1** Record idle frame, stack, handle, pending I/O and restart counts and cleanup bounds.
- [x] **3.2** Release shared frames only after the last owner exits in either exit order.
- [x] **3.3** Repeat process creation and teardown and check stack mapping reuse.
- [x] **3.4** Verify remote TLB invalidation completes before unmapped frames are reused.
- [x] **3.5** Stress cross-CPU wakeups under preemption and check for missed wakeups.
- [x] **3.6** Migrate a running workload and check process lookup during migration and exit.
- [x] **3.7** Stall an IPC peer and verify blocked callers return within a documented limit.
- [x] **3.8** Stall device requests and verify queue capacity returns after timeout.
- [x] **3.9** Force launch failures and child exits and compare resource counts with baseline.
- [x] **3.10** Restart a daemon mid-request and verify port cleanup and client recovery.
- [ ] **3.11** Run the overnight workload below and publish peak and final counts.

**Pass when** an overnight multicore run combines builds, filesystem traffic, memory
pressure and service failures without hangs or data loss. After cleanup, resource counts
must return to documented bounds and other users must still be able to launch programs.

### Reliability results, 2026-12-29

Tested on the `dev` working tree based on `aeaa8c8`, external rsh `327b168`, QEMU
11.0.3 Q35/TCG, CPU max, 4 GiB RAM. The live ISO ran without a data disk for the
process tests. These results do not qualify either physical machine.

| After each of 50 foreground exits | 1 vCPU | 4 vCPUs |
| --- | ---: | ---: |
| Free frames | 63,495 | 63,492 |
| Reserved kernel stack bytes | 6,356,992 | 6,369,280 |
| Cached stack mappings | 1 | 1 |
| Open file descriptors | 21 | 21 |
| Outstanding disk commands | 0 | 0 |
| Service restarts | 0 | 0 |

- **3.1–3.3, 3.9.** Within each run allow at most four frames of variation, no growth
  in stack reservations or descriptors, a stable cache and zero outstanding I/O.
  Stack mappings remain allocated for reuse. Both clone exit orders passed. Overlapping
  stacks failed twice with matching cleanup counts. Failed exec, shell replacement,
  signal termination of sleeping and CPU-bound children and subsequent launches passed.
- **3.4–3.6.** In the fault build all three peers acknowledged kicks and TLB flushes
  before each of five private image releases. A kernel worker ran 64 slices alternating
  between APs 1 and 2. Each slice required timer accounting and a successful BSP lookup.
  Lookup failed after removal as expected. This exercises cooperative kernel handoff.
  Migrating arbitrary user tasks and reclaiming concurrently mapped pages remain open.
- **3.7, 3.10.** A live policyd withheld its reply for 1,024 yield-and-poll attempts.
  Init then released the test daemon, observed exit 42, drained one stale reply, started
  one replacement and confirmed fresh rules. Four subsequent commands passed. The limit
  counts polls, not milliseconds. General blocking IPC and ext4d restart remain open.
- **3.8.** All 14 NVMe cases passed. With both LBA sizes a delayed read kept its DMA
  page until a matching success arrived. A fresh read then reused the queue and the
  outstanding count returned to zero. Unconfirmed writes and flushes stay quarantined.
  VirtIO timeout recovery remains separate.

Early SMP runs exposed a triple fault on the first scheduler interrupt and a missed
wakeup on handoff 19. Loading per-CPU descriptor tables and checking pending work with
interrupts masked fixed these cases. A trial starting all AP timers at boot stalled
before init. The passing test starts a timer on the worker CPU for each slice.
Continuous scheduling on every AP remains unqualified.

Reproduce from the repository root. Build the normal ISO last to restore the live payload.

```sh
SERIX_TEST_POLICY_EXIT=1 SERIX_TEST_SMP=1 make iso ISO=/tmp/serix-recovery.iso
python3 scripts/userland-smoke.py --policy-recovery /tmp/serix-recovery.iso
make iso
scripts/boot-smoke.sh serix.iso boot-smoke.log 120
python3 scripts/userland-smoke.py --reliability
python3 scripts/nvme-smoke.py
```

## 4. Make applications portable

Build on explicit descriptor inheritance, pipes, redirection and the [native ABI](KERNEL_API.md).
Add terminal control, job control, signals, process replacement, threads, TLS, shared mappings
and dynamic linking as ports require them. Define close-on-exec and authority delegation
before exposing process cloning. Implement a POSIX library over native capabilities and
port a shell, editor, build tools and their tests.

- [x] **4.1** List daily applications and document browser memory, graphics and IPC needs.
- [x] **4.2** Test descriptor inheritance and close-on-exec across fork and exec.
- [x] **4.3** Check that cloning cannot expand grants and failed exec preserves parent handles.
- [x] **4.4** Verify terminal ownership and signal delivery by interrupting a foreground pipeline.
- [x] **4.5** Suspend a job, run another command and resume the first job.
- [x] **4.6** Run two threads with distinct thread-local values and join both.
- [x] **4.7** Share a mapping and verify one process can exit while the other keeps using it.
- [ ] **4.8** Load a shared library and report a missing dependency cleanly when a port needs it.
- [x] **4.9** Run POSIX file and process tests through the capability-backed library.
- [x] **4.10** Port a shell and run its pipeline and redirection tests.
- [x] **4.11** Port an editor and reopen a saved source file.
- [ ] **4.12** Port build tools and run a sample project’s test suite.

### Development results on 2026-12-29

Ten checks passed for the native application profile on dev based on `8c9127e`.
The full milestone remains open. See [application requirements and reproduction
commands](APPLICATIONS.md) for the proposed workload and next steps.

- QEMU 11.0.3, Q35/TCG, CPU max, 4 GiB, one and four vCPUs. The portability
  suite ran twice through process teardown per configuration. It checked denied
  grants, failed and successful exec, descriptor reuse, thread joins and fork isolation.
- Thread storage is one word per task. Explicit sharing covers one aligned 4 KiB
  image page across fork. The POSIX checks cover a Rust file and process subset.
  ELF TLS, general shared mappings and a C library remain open.
- The shell and editor checks use native applications. Workspace rsh passed stop,
  continue, pipeline interruption and redirection with PS/2 and USB input.
  The default ISO still uses external rsh. Both images booted to a prompt.
  The 8 KiB line editor reopened saved source. Saves truncate in place.
- The userland matrix covered recovery and 50 launches per CPU configuration.
  After final stop and terminal cleanup changes, targeted process, shell, USB,
  UEFI boot and descriptor inheritance tests passed. No physical laptop was tested.

**Pass when** a user can interrupt a foreground pipeline, resume a job, edit source and
build a real project entirely in Serix. Failed launches must preserve parent handles,
and children must receive only the rights granted to them.

## 5. Get online and isolate users

See the [M5 implementation and test plan](M5.md).

**13 of 14 checks passed in the QEMU profile on 2026-12-30.** The profile uses a
small loose-object HTTPS repository, restricted account sessions and manual UEFI
fallback on a disposable disk. Physical laptop Wi-Fi remains open. The M5 test
record describes the limits of each check and the outstanding hardware work.

- [x] **5.1** Send and receive an Ethernet frame on a test network (QEMU VirtIO).
- [x] **5.2** Grant socket access to one process and verify denial for another.
- [x] **5.3** Exchange UDP datagrams and obtain a DHCP lease.
- [x] **5.4** Resolve a hostname and handle a DNS timeout.
- [x] **5.5** Transfer a file over TCP and detect a dropped connection.
- [x] **5.6** Synchronize the clock and check the resulting time against the source.
- [x] **5.7** Complete a TLS handshake and reject an invalid certificate.
- [x] **5.8** Connect over SSH and reject a changed host key.
- [x] **5.9** Log in as two users and verify private home access in both directions.
- [x] **5.10** Store a credential and verify the other user cannot retrieve it.
- [x] **5.11** Clone with Git over HTTPS or SSH and retry after disconnecting.
- [ ] **5.12** Join Wi-Fi on the reference laptop and reconnect after a link loss.
- [x] **5.13** Reject a modified signed update before installation.
- [x] **5.14** Install a valid signed update and exercise the phase 2 rollback path.

**Pass when** two unprivileged users can log in, clone over HTTPS or SSH and keep their
private files and credentials separate. Reject a tampered update, install a valid update
and recover from a dropped network connection.

## 6. Self-host Serix

Port the compiler, linker, debugger, package manager and Rust toolchain required by the
workspace. Package the bootloader and filesystem tools used to construct the installation
image. Pin dependencies, document the bootstrap chain and preserve a known-good boot entry.

- [ ] **6.1** Document the bootstrap chain and pin tool versions and dependencies.
- [ ] **6.2** Compile, link and run a small native program inside Serix.
- [ ] **6.3** Stop at a debugger breakpoint and inspect a local variable.
- [ ] **6.4** Install and remove a test package with its dependencies.
- [ ] **6.5** Build and test a Rust crate using the guest toolchain.
- [ ] **6.6** Package bootloader and filesystem tools and create a bootable test image.
- [ ] **6.7** Build the workspace and installation image from a clean guest checkout.
- [ ] **6.8** Boot the new image, run regressions and verify the known-good entry still boots.
- [ ] **6.9** Repeat the clean build and explain differences in image hashes.

**Pass when** Serix can clone a clean checkout, build the complete system inside the guest,
boot that build and run its regression suite. Compare repeated clean builds and account
for any differences. Record the tool versions and image hashes.

## 7. Deliver a daily-use desktop

Build accelerated graphics, shared display buffers, a compositor, window management,
fonts, text input, clipboard, audio and suspend/resume. Port a terminal, file manager
and browser. Test application isolation and recovery from a compositor failure.

- [ ] **7.1** Render an accelerated test scene and record frame times.
- [ ] **7.2** Display two clients’ shared buffers and deny cross-client buffer access.
- [ ] **7.3** Move, resize and focus windows without routing input to the wrong client.
- [ ] **7.4** Render fonts and type editable text in a terminal.
- [ ] **7.5** Copy and paste between applications and check clipboard access controls.
- [ ] **7.6** Open, rename and reopen a file through the file manager.
- [ ] **7.7** Play audio during a build and record interruptions.
- [ ] **7.8** Load a page in the browser and verify a downloaded file.
- [ ] **7.9** Restart the compositor and check client recovery and isolation.
- [ ] **7.10** Repeat suspend and resume with input, network and saved files checked each time.
- [ ] **7.11** Record the full laptop workday described below.

**Pass when** the reference laptop completes a workday of browsing, editing, builds,
audio and repeated sleep/wake cycles with working input, network and saved files.

## 8. Broaden compatibility

Expand the tested device and application matrix. Add accessibility, localization,
security maintenance and upgrade support across releases. Prioritize Linux compatibility
by measuring which applications need binary support, then test each supported interface
against its documented behavior and Serix capability rules.

- [ ] **8.1** Publish a hardware matrix with tested revisions and known failures.
- [ ] **8.2** Publish application results and identify gaps requiring Linux binaries.
- [ ] **8.3** Test each selected Linux interface for documented behavior and capability denial.
- [ ] **8.4** Complete a keyboard-only workflow and test assistive access to controls.
- [ ] **8.5** Switch locales and verify text input, glyphs and formatting.
- [ ] **8.6** Publish maintenance dates and a security update procedure for each release.
- [ ] **8.7** Reproduce install, upgrade, rollback and security updates for each supported release.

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