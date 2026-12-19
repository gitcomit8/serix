# Serix repository guidance

## Branch policy

Ayaan's current instruction is to work exclusively on `dev` until further notice. Keep the working tree on `dev`; commit and push development changes there when authorized. Do not create or switch to another branch or promote changes to `main` without a new instruction. Release tags are published only when requested.

## Project baseline

Serix v0.1.0 is a hybrid x86_64 `#![no_std]` Rust kernel with Limine v10.x, a capability-gated native ABI, 22 Cargo workspace members and a portable BIOS/UEFI live ISO. `init` starts ext4d, switches to read-only ext4, starts policyd and supervises Ring 3 rsh. A separate ext4 data partition can provide persistence at `/mnt`. Recovery kshell is Ring 0. v0.1.0 passed QEMU BIOS/UEFI and the full userland tests; the preceding v0.0.9 release booted to rsh on a physical laptop.

Next work is B9 descriptor inheritance and shell pipelines/redirection, native NVMe storage, ext4 reliability and USB/xHCI/HID. See [roadmap](docs/ROADMAP.md), [architecture](docs/ARCHITECTURE.md), [native ABI](docs/KERNEL_API.md) and [userland](docs/USERLAND.md).

## Build and test

The default Cargo target is `x86_64-unknown-none` with build-std. Use nightly plus `rust-src` and the bare-metal target. Host-side library tests must be run outside the workspace or with appropriate host Cargo configuration.

```sh
cargo build -p kernel --release
make init
make iso data
scripts/boot-smoke.sh serix.iso boot-smoke.log 120
python3 scripts/userland-smoke.py
make run
qemu-system-x86_64 -machine q35,accel=tcg -cpu max -m 4G -smp 4 -cdrom serix.iso -serial stdio -d int,cpu_reset -no-reboot
make run-gdb
cargo fmt
cargo clippy
```

The ISO build uses xorriso, make, a C compiler, sfdisk and e2fsprogs. Extended tests use Python 3 and GNU binutils. `make run` boots only the ISO with default QEMU Q35/TCG, CPU max, 4 GiB RAM and four CPUs. `make run-host` is the KVM host-passthrough path (capped at 16). `make data` creates the optional GPT ext4 fixture; `make disk` and `make gptdisk` are separate fixtures. `make run-gdb` uses the debug ISO and debug kernel with KASLR disabled. Attach GDB to port 1234.

CI builds the ISO and runs the boot and userland recovery matrix. The latter covers 50 command launches on one and four CPUs, crash recovery, power and capability checks. The release workflow extracts the section for the pushed tag from CHANGELOG.md.

## Implementation map

- `kernel/src/main.rs` is the BSP entry; `kernel/src/init/` owns ordered startup. The [boot reference](docs/BOOT_PROCESS.md) is canonical.
- `memory/` owns the 65,536-frame boot pool, fixed 1 MiB heap at `0xFFFF_C000_0000_0000`, shared kernel stack region at `0xFFFF_B000_0000_0000`, SLUB and VMAs. Read HHDM offset from Limine. User images normally start at `0x200000`; stacks are 16 KiB user and 1 MiB kernel. User frames and lower-half page tables are reclaimed after switch-away; process stack mappings are recycled.
- `task/` owns local logical CPU run queues and current-task tracking, WFQ and FXSAVE/FXRSTOR (x87/SSE). `kernel/src/gdt.rs` updates TSS.RSP0 and syscall stacks via hook. APs start via Limine MP; general SMP migration remains pending.
- `apic/`, `idt/`, `hal/`, `acpi/` handle interrupt paths, platform parsing, timers and diagnostics. Timer vector 49, PS/2 is 33, VirtIO 34–41, and IPI 0xF0–0xF2. LAPIC timer mask register is 0x320.
- `kernel/src/syscall.rs`, `capability/src/dispatch.rs`, and `ulib/src/lib.rs` define the native 35-call v0.1.0 ABI and its development extensions. RAX number, RDI/RSI/RDX/R10/R8 args; first two args are slot and generation on protected calls. EXIT, YIELD, GETPID and GETPPID are unprotected. Open/duplicate return opaque generation tokens. Unknown numbers return -38. Use matching ulib wrappers.
- `loader/` handles static ELF parsing; `kernel/src/process.rs` maps segments, copies argv/envp, stages scoped grants and reclaims failed/exited tasks.
- `drivers/`, `fs/`, `vfs/` support VirtIO, GPT, FAT32, ext2 bootstrap, ext4 proxy and mount table. `ext4d` and `policyd` are Ring 3 daemons. `ipc_types::Message` has 128 bytes payload, full struct 152 bytes. `rsh/` builds against `ulib`. The 96 MiB GPT live payload is loaded by Limine at `/dev/live` and never written.

## Invariants and style

- Initialize serial before diagnostics, IDT before interrupts, heap before allocations, scheduler before preemption. Hold scheduling paused from before timer startup until boot diagnostics complete. Each AP masks timer during its initialization and uses logical CPU indices.
- An external IRQ handler acknowledges EOI as appropriate before returning, or before switching tasks for timer. AP readiness uses Acquire/Release. Protect global locks from local preemption, especially serial/console locks.
- Never reclaim the active address space, executing stack, or a frame still accessible to any owner. Kernel tasks use `memory::kernel_root`. Do not assume stack pages are physically returned to the pool, nor that generalized shared mapping or task migration is safe yet.
- Use `PhysAddr`/`VirtAddr`, read HHDM response, and maintain separation between kernel and user linker scripts.
- Hard tabs, 8-column tab width, 100-character max line width; C-style block comments for functions; global `Once<Mutex<T>>` when appropriate. Native syscall wrappers `serix_*`, interrupt handlers `*_handler`. Conventional commit `<type>(<scope>): <subject>`.
- Update actual ABI, architecture and release status in corresponding documentation. Preserve historical plans as dated context and record actual validation results. No claims of hardware validation without an observed result.

## Debugging

Serial is primary for QEMU, framebuffer checkpoints and panic fallback are valuable on hardware without serial. Use QEMU `-d int,cpu_reset -no-reboot` to catch CPU resets, `make run-gdb` with `gdb target/x86_64-unknown-none/debug/kernel`, and the smoke logs in CI. See [interrupt handling](docs/INTERRUPT_HANDLING.md) and [graphics](docs/GRAPHICS_API.md).

## Search Conventions

**Always use Serena for codebase searches** — never fall back to `grep`, `rg` (ripgrep), `find`, or shell-based text search tools. Serena provides semantic symbol search, reference finding, declaration navigation, and diagnostics via its LSP-backed index.

- **Find a symbol / function / struct**: Use Serena's `find_symbol` or `get_symbols_overview`
- **Find usages / references**: Use Serena's `find_referencing_symbols`
- **Navigate to declaration**: Use Serena's `find_declaration`
- **Find implementations**: Use Serena's `find_implementations`
- **File search**: Use Serena's `find_file` or `list_dir`
- **Pattern search**: Use Serena's `search_for_pattern`
- **Diagnostics**: Use Serena's `get_diagnostics_for_file` or `get_diagnostics_for_symbol`

Only revert to shell tools if Serena is unavailable or explicitly requested otherwise.


## x86-64 Hardware Reference

When referencing the Intel SDM for architectural details — register layouts, instruction encodings, memory model rules, interrupt descriptors — **always invoke the `x86-sdm` skill first**. It provides structured guidance for low-level x86 work.

- **Skill**: `.claude/skills/x86-sdm/SKILL.md` — invoke with `/x86-sdm` when implementing/debugging low-level x86 code
- **Converted specs**: `docs/specs/intel-sdm/INDEX.md` — chapter-split Markdown from Intel SDM Vol. 3
- **Verified notes**: `docs/hw-notes/` — your own distilled register layouts with SDM citations
- **Page verifier**: `python3 scripts/sdm_page.py <vol> <pdf_page>` renders a PDF page to PNG
- Always check `docs/hw-notes/` first, then the converted spec, then verify bit positions via `sdm_page.py`


# Claude Code Token Optimization Rules
- ALWAYS use explicit `offset` and `limit` arguments when using the `Read` tool on files larger than 100 lines. Never ingest a whole file if only modifying a specific function.
- When running `grep` via bash, always pipe the output through `head` (e.g., `grep -n "pattern" ... | head -n 50`) to avoid token-dense output dumps.
- Avoid raw `cat` commands on large files. Use the built-in `Read` or `Grep` tools instead.
- If a command generates long log or build outputs, pipe it into `tail -n 100` or filter for explicit keywords.


#NOTE
Always use the user's name in response
The user's name is Ayaan
