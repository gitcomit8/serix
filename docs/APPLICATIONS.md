# Application portability on dev

The initial workload is a developer editing and testing a small source tree. These
are proposed applications and acceptance checks. Only the results in the
[roadmap](ROADMAP.md#4-make-applications-portable) describe tested support.

| Daily task | Initial application | What a port must prove |
| --- | --- | --- |
| Run commands | rsh and core utilities | A foreground pipeline can be interrupted while a background job survives. |
| Edit source | Native edit, then a full-screen editor | Reopen saved text, handle a failed save and redraw after a resize. |
| Review changes | Git and a pager | Read a large diff through a pipe and retain the repository after reboot. |
| Build and test | Make, a compiler and linker, then Cargo | Build from a clean tree, propagate a failed test and rebuild only changed inputs. |
| Read documentation | A browser with an isolated renderer | Render a local document, scroll, select text and recover after renderer exit. |
| Work remotely | SSH client | Verify a host key and restore terminal state on disconnect. |

## Browser experiments before choosing interfaces

Start with offline HTML and an image. Use the same page for cold start, a second tab,
repeated resize, tab close and renderer termination. Record peak and final user frames,
kernel heap, page tables, open descriptors, queued requests and time to first paint.
Add network access after the local tests pass.

- **Memory.** A tightly packed 1920 × 1080 surface at four bytes per pixel uses
  8,294,400 bytes. Two buffers need 16,588,800 bytes, or 4,050 pages at 4 KiB each
  before stride padding. Measure decoded image, font, script and cache memory
  separately. Test allocation failure without losing the other tab. The current
  65,536-frame pool has a 256 MiB ceiling shared with kernel and other allocations.
- **Graphics.** Start with software rasterization into a writable back buffer.
  Give the compositor read access to the submitted surface. Validate dimensions,
  stride, format and damage rectangles before presentation. Replace a resized surface
  only after the old consumer releases it. Measure missed frames while scrolling.
- **IPC.** Keep bulk pixels out of the 128-byte message payload. Send a validated
  surface capability, request ID and damage metadata. Bound outstanding requests.
  Reject stale replies, close transferred handles on cancellation and release
  buffers after the final reader exits. The single fork-shared page is too small
  for a window surface. Arbitrary buffer delegation remains future work.
- **Isolation.** Keep filesystem and network authority in a broker. Give each
  renderer only its surface, event channel and explicitly opened content. Check
  that restarting one renderer leaves another tab usable.

## Build and test

From the repository root, use a normal ISO for the default shell. The portability
script replaces the shell only on private images. It uses the workspace rsh binary
for job control and a separate diagnostic for process and memory tests.

```sh
make iso data
cargo build -p rsh --release
python3 scripts/portability-smoke.py
python3 scripts/userland-smoke.py
```

To use the workspace commands interactively, build a separate image with
`make iso RSH_BIN=target/x86_64-unknown-none/release/rsh ISO=workspace.iso`.
This changes the staged payload. Run `make iso` to restore the default staging tree.

## Remaining work

Select the first application that actually needs a shared library. Record its
loader, relocation and symbol requirements, then test a successful load and a
missing dependency. For build tools, start with a two-file program and a test
target. Check clean builds, incremental builds, a failed assertion and a
successful rerun inside Serix. Host-side Cargo builds do not satisfy this check.
