# Ring 3 rsh

> Current implementation: Serix v0.1.0 · 2026-12-19 · `dev`

The workspace shell exercises development terminal and job control. Normal `make rsh` and `make iso` fetch the standalone [rsh repository](https://github.com/gitcomit8/rsh/tree/main). Build this workspace version explicitly with `RUSTFLAGS="-C relocation-model=static" cargo build -p rsh --release` and use `make iso RSH_BIN=target/x86_64-unknown-none/release/rsh` to package it. The live init process stages the shell until both executable directory grants (`/ubin` or legacy `/bin`, plus `/usr/bin`) are ready, then waits and restarts it after exit or fault.

| Command | Behavior |
|---|---|
| `pwd`, `cd DIR`, `ls [-i] [DIR]` | Local cwd, directory handles, inode listing |
| `cat FILE`, `run PROGRAM [ARGS]` or `PROGRAM [ARGS]` | Scoped external invocation and exit status |
| `echo`, `set`, `get`, `if`, `repeat`, `history` | Shell variables, simple control and command history |
| `export NAME`, `unset NAME`, `env` | Propagate selected shell variables to child environments |
| `wc [FILE]`, `true`, `false` | External stream counting and status utilities |
| `start PROGRAM [ARGS]`, `jobs`, `wait [PID]` | Background children, idle reaping and retained exit status |
| `stop PID`, `cont PID` | Suspend or resume a tracked background child |
| Ctrl-C | Interrupt a foreground program or pipeline and recover the prompt |
| `clear` | ANSI erase and home |
| `exit [code]`, `shutdown`, `reboot` | Exit/restart by init, or authorized supported power transition |

`ulib::paths` normalizes local paths without climbing above root, `state.rs` maintains cwd and up to 64 history entries, `tokenizer.rs` parses arguments, `builtins.rs` handles built-ins, and `commands.rs` handles directory operations and native spawn. `echo $?` displays the previous command status. `run missing` reports 127; denied launches return 126. Background children have EOF on stdin so they cannot consume the shell terminal input. The shell inherits selected standard streams and passes its PWD and exported environment on spawn. The development shell supports unquoted `|`, `>` and `>>` for external programs. RAM-file truncation, new writable files and append work; existing ext4 files with inline initialized extents can be truncated; deep extent-tree truncation is pending. Explicit non-stdio mappings are available through the native spawn API. The shell's persistent state uses a reclaiming allocator.

The source originates from the rsh revision named in [payload documentation](../payload/README.md). See bundled [license](LICENSE). Test with `make iso data` and `python3 scripts/userland-smoke.py`.


Run `python3 scripts/portability-smoke.py` after building the default ISO and
workspace rsh. The test uses private ISO copies for this shell. Stopped jobs
must be resumed before waiting. Signals are limited to local children and the
foreground group supports at most 16 stages.
