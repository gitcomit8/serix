# Serix filesystem hierarchy design

> Design discussion · 2026-12-21 · Development on `dev`

## Agreed direction

Ayaan selected a Serix-native hierarchy with familiar `/proc`, `/dev`, `/home`,
and `/etc` directories, plus `/ubin` for executables intended to be run by users.
The installed system must permit administrator modification of persistent
system files. Installed applications share system binaries and libraries to
avoid copying common runtime dependencies into each application directory.
Native access control is capability-based, with elevated users managing the
system and LES policy governing grants. A POSIX compatibility environment may
provide Unix path and permission conventions for compatible applications.

The current live ISO layout is documented in [USERLAND.md](USERLAND.md).
This design describes the proposed installed hierarchy.

## Proposed root layout

```text
/
├── boot/              Bootloader, kernel and boot configuration
├── system/
│   ├── bin/           Internal system executables
│   ├── lib/           Shared libraries and runtime components
│   ├── drivers/       Loadable driver components when supported
│   └── services/      System services and service definitions
├── ubin/              Actual user-facing executable files
├── apps/              Application manifests, resources and private components
├── etc/               Administrator-managed system configuration and policy
├── home/
│   ├── <user>/        Personal user directory
│   ├── bin/
│   │   └── <user>/    Personal executable files
│   ├── config/
│   │   └── <user>/    Per-user application configuration
│   ├── cache/
│   │   └── <user>/    Per-user application caches
│   └── data/
│       └── <user>/    Persistent per-user application data
├── dev/               Device interfaces
├── proc/              Process and kernel information
├── state/
│   ├── logs/          Persistent system logs
│   ├── cache/         Rebuildable caches
│   └── data/          Persistent service and package-manager state
├── run/               Volatile runtime state
├── volumes/           Mounted additional filesystems
├── tmp/               Disk-backed temporary files
└── ramfs/             RAM-backed, grows with allocated data up to a RAM-based limit
```

The root names retained above and the role of `/ubin` reflect the agreed
direction. The detailed subdirectory names, package manifest format and
installation rules remain proposals for further discussion.

## Shared application installation

Application packages install user-facing executables into `/ubin`, common
libraries into `/system/lib`, and application-specific resources and metadata
into `/apps/<application>`. For example:

```text
/ubin/editor
/system/lib/libtext.so
/system/lib/libui.so
/apps/editor/manifest.toml
/apps/editor/resources/
/etc/editor/
/home/config/ayaan/editor/
/home/cache/ayaan/editor/
/home/data/ayaan/editor/
/home/ayaan/
```

Another application can depend on the same compatible shared libraries.
Package management must track which packages own installed files and which
versions of dependencies they require, so shared components can be upgraded
and removed safely. Multiple incompatible shared-library versions may coexist.
Package updates are mandatory transactions, with staged changes, durable
recovery information and commit or rollback of an interrupted transaction.
Persistent filesystem snapshots are outside the design. Uninstallation
preserves per-user application configuration and data by default; an explicit
purge may remove them. Applications may ship genuinely private components when
necessary. Dynamic linking, library ABI versioning, dependency resolution and
package transactions are prerequisites for supporting this layout fully.

Administrators are able to modify installed system and application files.
Ordinary user access is governed by the capability and LES policy model.
An executable's presence in `/ubin` does not itself grant privileged authority.
The shell and service manager will need explicit executable-directory grants
and launch policy appropriate to the new hierarchy.

## Hybrid capability launch policy

Ayaan selected a hybrid native capability model. Desktop applications receive
narrowly scoped capabilities by default, including their own configuration,
cache and data directories. Opening a user-selected file or directory grants
the application the appropriate access to that object. Users can manage
persistent application grants and grant trusted applications broader access.

Programs launched from a shell inherit the appropriate capabilities delegated
by that shell, preserving practical CLI workflows. Inheritance is explicit:
the launch path identifies the capabilities and attenuated rights being
transferred. Elevated users retain administrative control over system policy
and permission grants.

This policy builds on native capabilities and LES. A user account identifies
the principal and determines which authority can be delegated. Detailed
desktop file-picker mediation, persistent grants, revocation, shell defaults
and compatibility behavior require implementation design.

## Package distribution

Ayaan selected decentralized, signed, content-addressed packages, with an
optional official Serix catalog for discovery. Independent publishers may
distribute packages through their own repositories. Signed manifests describe
file content, compatible dependencies and requested capabilities. Identical
downloadable content is identified by digest and can be reused by the package
manager. This complements the shared installed-library model and actual files
in `/ubin`. Publisher trust roots, manifest encoding and catalog protocols
remain implementation design work.

## Per-user application configuration, caches and data

Ayaan selected separate per-user namespaces for application configuration,
cache files and persistent application data:

```text
/home/
├── ayaan/                 Personal files
├── bin/
│   └── ayaan/             Personal executables
├── config/
│   ├── ayaan/
│   │   ├── editor/
│   │   └── browser/
│   └── <other-user>/
│       └── editor/
├── cache/
│   ├── ayaan/
│   │   ├── editor/
│   │   └── browser/
│   └── <other-user>/
│       └── editor/
└── data/
    ├── ayaan/
    │   ├── editor/
    │   └── browser/
    └── <other-user>/
        └── editor/
```

Personal executables use `/home/bin/$USER/`. The path conventions are `/home/config/$USER/<application>/` for persistent
per-user configuration, `/home/cache/$USER/<application>/` for rebuildable
per-user caches, and `/home/data/$USER/<application>/` for durable application
data such as databases and browser profiles. `$USER` denotes the account name. Access to each user's
directories must be governed by the account identity and granted capabilities.
The account naming rules must account for the reserved `bin`, `config`, `cache` and `data`
directory names.

## Installed storage and system policy

- Start with ext4 and develop a native Serix filesystem later.
- The standard installation uses an EFI partition and a system partition
  containing the installed hierarchy, including home and persistent state.
- Additional supported volumes are automatically mounted under
  `/volumes/<label>/`. Volume identity, collision handling, write policy and
  handling of unsupported or damaged filesystems need further design.
- Encryption is deferred.
- `/tmp` is disk-backed on an installed system but volatile by contract:
  init purges its contents recursively at every boot before the bind mount,
  so a data volume never carries stale temporary state into a session.
  `/ramfs` is RAM-backed and allocates memory as files grow, subject to a
  limit derived from installed usable RAM. The accepted default limit is
  usable installed RAM divided by eight (12.5%); administrator
  configurability is deferred to the installed-system work, where the
  policy layer exists. Memory is allocated on demand, and allocations remain
  constrained by actual available memory. Quota accounting and pressure
  behavior still need implementation design.
- Native permissions are entirely capability-based, with elevated users
  exercising administrative control. The POSIX environment is the place for
  legacy Unix paths and compatibility permissions.
- Service executables and definitions reside together in `/system/services/`.
- System-wide executable files reside directly in `/ubin/`; personal
  executables reside in `/home/bin/$USER/`.

## Decisions still open

- Implement the hybrid launch policy, including desktop file selection, persistent grants, revocation and shell inheritance defaults.
- Package publisher trust and source configuration, manifest format and catalog protocol.
- RAM filesystem quota accounting and low-memory behavior.
- Library compatibility and dependency identity, transaction recovery protocol,
  persistent capability metadata, volume policy, and migration from the live ISO
  layout.

## Incremental implementation

The development live image now packages the common coreutils ELF at
`/system/bin/core` and exposes user-facing commands in `/ubin` using real ext4
hardlinks. Init delegates `/ubin` as its first executable search directory and
`/usr/bin` as the second while boot services reside in `/system/services` on their respective
payload partitions. The older `/bin` entries remain transitional live-image hardlinks, with
init able to fall back to that directory when an older payload lacks `/ubin`.
Ordinary file lookup grants no executable-directory spawn authority. QEMU verified that native command entries share the core inode and that a disposable payload without `/ubin` boots and launches a command through the legacy search directory. The full userland regression matrix passed, including the new native executable-directory authority check.

The boot contract uses `/system/services/init` and `/system/services/ext4d`
on the bootstrap partition and `/system/services/policyd` on the read-only
root. Init retains exclusive administrative spawn authority for the services.
QEMU verified normal boot, service lookup, denied shell launch and recovery
when the relocated ext4d executable is missing. Rebuild the payload together
with the kernel because the bootstrap contract has changed.

A freshly created `make data` fixture provisions `/home/ayaan`,
`/home/{bin,config,cache,data}/ayaan`, and `/tmp` on ext4. Init mounts the
data volume at `/mnt` and bind-mounts its `home` and `tmp` directories.
Existing data images without these directories retain the previous live
behavior. Ayaan is the initial fixture account name; account authentication
and per-user grants are still pending. QEMU verified writes through both
mounts and persistent home contents after reboot.

Automatic provisioning extends the fixture contract: only a GPT partition
named `serix-data` on a non-boot disk is eligible, and init creates the same
hierarchy plus `/tmp` on first boot when the volume is empty. Provisioning is
idempotent across boots and never removes existing entries; a conflicting
regular file at `/home` or `/tmp` suppresses that bind mount and is reported
as `[init] persistent <target> unavailable`. Writable directory opens grant
administrators the metadata right required by mkdir/rmdir. QEMU verified
empty-volume provisioning, reboot idempotence, conflict preservation and
host `e2fsck -fn` cleanliness on disposable 64 MiB images
(`scripts/userland-smoke.py --provision-only`).

Disk-backed `/tmp` is now purged at every boot. Init removes all entries,
recursively and unconditionally, after mounting `/mnt` and before the
`/tmp` bind mount, printing `[init] purged N stale /tmp entries` when it
removed anything; `/home` is untouched. QEMU verified stale nested entries
are gone after reboot while `/home` contents persist, with host `e2fsck -fn`
clean. The purge exposed a latent ext4 unlink defect: freeing the final
link cleared the bitmap bits but left the inode-table entry with a live
link count and extents, which `e2fsck` reports as unattached inodes and
bitmap differences. `free_inode` now zeroes the freed inode's table slot,
which also fixes the rmdir and create-rollback paths that share it.

`/ramfs` now mounts at boot and allocates file data in physical frames on
demand, with a shared quota of one eighth of the usable Limine memory map
rounded down to the page size. File growth also checks the available boot
frame pool and fallible frame-list allocation. Truncation or final inode
release returns frames. The quota covers file data; directory and inode
metadata use the existing fixed kernel heap. Administrator quota
configuration remains pending. QEMU verified a cross-page write, zero
filled gaps, oversized-write refusal and truncate/rewrite.

Next increments complete the installed writable-volume contract. Native process-image replacement now uses a delegated executable directory
and preserves the caller’s capability namespace. Dynamic linking
and persistent capabilities remain prerequisites for the complete application
installation model.

The ext4 write path now stops on allocation failure instead of treating block
zero as a successful allocation. The kernel proxy bounds offsets to the
32-bit wire protocol and checks reply lengths and operation IDs for transfers
and directory enumeration. QEMU verified file creation, reading, append,
listing and truncation on the writable data disk.
