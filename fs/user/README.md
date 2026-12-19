# Userspace filesystem feature split

> Current implementation: Serix v0.1.0 · 2026-12-19 · `dev`

This Cargo member builds the shared filesystem sources for ring-3 ext4d without linking kernel-only parts. The main filesystem crate provides the block device, registry, parser/operation and VFS proxy interfaces. The separate manifest is used by `ext4d` to avoid feature unification with the kernel build. See [`Cargo.toml`](Cargo.toml), the [filesystem reference](../README.md), and [ext4d](../../ext4d/README.md). Use `make ext4d` or `make iso` to build the live service with its correct linker configuration.
