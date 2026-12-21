# Serix filesystem hierarchy design

> Design discussion · 2026-12-21 · Development on `dev`

## Agreed direction

Ayaan selected a Serix-native hierarchy with familiar `/proc`, `/dev`, `/home`,
and `/etc` directories, plus `/ubin` for executables intended to be run by users.
The installed system must permit administrator modification of persistent
system files. Installed applications share system binaries and libraries to
avoid copying common runtime dependencies into each application directory.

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
├── ubin/              User-facing command and application entry points
├── apps/              Application manifests, resources and private components
├── etc/               Administrator-managed system configuration and policy
├── home/
│   ├── <user>/        Personal user directory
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
└── tmp/               Temporary files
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
and removed safely. Applications may ship genuinely private components when
necessary. Dynamic linking, library ABI versioning, dependency resolution and
package transactions are prerequisites for supporting this layout fully.

Administrators are able to modify installed system and application files.
Ordinary user access is governed by the capability and LES policy model.
An executable's presence in `/ubin` does not itself grant privileged authority.
The shell and service manager will need explicit executable-directory grants
and launch policy appropriate to the new hierarchy.

## Per-user application configuration, caches and data

Ayaan selected separate per-user namespaces for application configuration,
cache files and persistent application data:

```text
/home/
├── ayaan/                 Personal files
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

The path conventions are `/home/config/$USER/<application>/` for persistent
per-user configuration, `/home/cache/$USER/<application>/` for rebuildable
per-user caches, and `/home/data/$USER/<application>/` for durable application
data such as databases and browser profiles. `$USER` denotes the account name. Access to each user's
directories must be governed by the account identity and granted capabilities.
The account naming rules must account for the reserved `config`, `cache` and `data`
directory names.

## Decisions still open

- Whether `/ubin` stores package-owned executable files directly or contains
  links to executable files in package directories.
- Administrator identity, user-managed installation locations and write authority.
- Library compatibility, shared-library versioning and update transactions.
- The primary installed filesystem format, volume partitioning, mount behavior
  and migration from the live ISO layout.

The next implementation work remains native userspace process management.
Filesystem and package layout migration will follow the design discussion.
