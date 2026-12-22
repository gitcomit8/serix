# Ring 3 policy service

> Current implementation: Serix v0.1.0 · 2026-12-19 · `dev`

`policyd` parses the payload TOML in `config.rs` and serves policy operations over its assigned IPC ports. `make policyd` builds the service for `/system/services/policyd` on the read-only ext4 userland. Init starts it after switching roots, requests policy reload, and waits for a successful reply with a nonempty rule set before launching rsh. The kernel LES bridge maintains a local snapshot and applies path authorization independently of the capability dispatch gate. Unmatched snapshot rules currently default to allow.

Port and policy file capabilities are pinned during bootstrap; ordinary children cannot reload policy or spawn `/system/services/policyd`. The `/proc/serix/cap-audit` file exposes capability audit records. Running-daemon restart and failure policy are future service-management work. See [userland B10](../docs/USERLAND.md#b10--syscall-authorization-and-delegation), [capability](../capability/README.md), and the [policy file](../payload/userland/etc/serix/policy.toml).
