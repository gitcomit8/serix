# Booted-ISO regression guide

Development branch `dev`. Covers the changes from
`06e1341dcf258dcfb9eebc4c22343e5d2fa82e4e` (v0.0.9 release preparation)
through the development HEAD containing this guide. All command blocks below
are intended for the Serix `rsh>` prompt. No host shell, network connection,
compiler, debugger or QEMU monitor is required for these manual checks.

Use an ISO built from the matching HEAD. The optional persistent storage
checks require an attached, disposable Serix ext4 data volume with the new
FHS directories already provisioned. The rest of the guide works with the
live ISO alone. Use the BIOS and UEFI boot options on your test machine if
both are available, and repeat on each machine you want to qualify.

[Galaxy Book5 hardware test guide](HARDWARE_TEST_GUIDE.md) · [M1–M5 results sheet](HARDWARE_RESULTS.csv)

## 1. Boot and keyboard

Watch the boot screen. A normal boot reaches `rsh>` after discovering the
live module, launching `/system/services/init`, starting ext4d and mounting
the read-only userland, and applying the policy with policyd. The `[input]`
line reports the number of xHCI controllers, recognized USB keyboards and
PS/2 readiness. The `[ramfs]` line reports its byte quota. A boot without a
data volume reports that none is available and continues normally.

At the prompt, type these lines using the keyboard under test.

```text
echo KeyboardOK 1234567890
echo ABC xyz
ls /ubin | cat
```

Use Shift, Caps Lock, Backspace and Enter. Confirm the entered characters
and output are correct. Test the laptop's built-in keyboard and a directly
attached USB keyboard separately where available. With a USB keyboard,
unplug and reconnect it, then type `echo Reconnected`. Repeat with different
USB ports. For a longer keyboard and transfer-ring check, type an echo command
containing several repetitions of the alphabet. See [KEYBOARD_TESTING.md](KEYBOARD_TESTING.md)
for the supported input paths and hardware-specific observations.

## 2. Filesystem hierarchy and executable lookup

```text
ls /
ls /ubin
ls /system/bin
ls /system/services
ls /usr/bin
ls -i /ubin
ls -i /system/bin
ls -i /bin
run hello Ayaan
run /system/services/policyd
echo $?
```

`/ubin` lists the user programs, including `ls`, `cat`, `echo`, `env`, `wc`,
`true`, `false`, `hello`, `sleep`, `ticks` and `selftest`. Most use the same
inode as `/system/bin/core`; compare their numbers in the three `ls -i`
outputs. `selftest` has its own executable inode. `/system/services` lists
`policyd`; bootstrap init and ext4d live on the bootstrap partition.
`/usr/bin/rsh` is still the supervised shell. `hello` prints `Hello, Ayaan!
argc=2`. Launching policyd directly is denied with exit status 126.

The shared core executable verifies the current native executable layout.
Dynamic linking, signed package installation, installed-system administration
and account-level permissions are future work from [FHS.md](FHS.md).

## 3. Paths, environment and commands

```text
pwd
cd /ubin
pwd
ls
cd ../usr/bin
pwd
cd ../../..
pwd
cd /
set name Ayaan
echo $name
export name
env
set name second
env
unset name
env
run hello Ayaan again
run missing
echo $?
true
echo $?
false
echo $?
```

`pwd` follows the shell directory. Traversal beyond `/` is refused and does
not change the working directory. `env` contains `PWD=/` and the exported
variable when present. After `unset`, `name` is absent. The second `hello`
call reports `argc=3`. Missing, true and false programs return 127, 0 and 1
respectively.

## 4. Pipelines, redirection, append and truncate

Use dedicated test filenames so that existing files are not overwritten.

```text
echo hello world > /ramfs/iso-guide-words
cat /ramfs/iso-guide-words
cat /ramfs/iso-guide-words | wc
echo another line >> /ramfs/iso-guide-words
cat /ramfs/iso-guide-words
cat /ramfs/iso-guide-words | wc
echo short > /ramfs/iso-guide-words
cat /ramfs/iso-guide-words
cat /ramfs/iso-guide-words | wc
echo hello world | cat | wc
echo forbidden > /ubin/iso-guide-forbidden
echo $?
```

Expected word counts are `1 2 12`, then `2 4 25`, then `1 1 6`. The pipeline
with `hello world` gives `1 2 12`. Append preserves the first line and `>`
truncates the file. Writing to `/ubin` fails because the live system is
read-only. The status should be nonzero.

## 5. Native ABI and explicit descriptor inheritance

Run the built-in diagnostic from the ISO. First create the byte-for-byte
copy it will compare against the packaged core ELF.

```text
cat /bin/core | cat > /tmp/serix-selftest-copy
selftest
echo $?
processcheck
echo $?
```

`selftest` checks protected syscall gates and rejects stale tokens, an unknown
syscall number, unauthorized spawn/exec/fork, unauthorized administration and
signal delivery, directory traversal, duplicate handles, generation reuse,
shared read cursors, read-only live storage, the RAM filesystem's quota and
zero-fill/truncation behavior, and exact pipeline bytes. Expected markers
include `syscall gate verified`, `directory and duplicate handles verified`,
`bounded ramfs growth, zero fill and truncation verified`, `pipeline bytes
verified` and `selftest complete`. The status is zero.

`processcheck` deliberately attempts an invalid duplicate fork grant, checks
that a child gets private memory and only explicitly selected capabilities,
verifies a shared open-file cursor after fork, checks child exit status, then
launches a child with a deliberately attenuated descriptor using spawn. Look
for `private VM, child status and shared descriptor cursor verified`,
`inherited descriptor authority verified` and `spawn descriptor cursor and
process selftest complete`. The status is zero. An assertion failure may
terminate the diagnostic or the shell; init should respawn the shell.

## 6. Background jobs, timers and signals

```text
ticks
sleep 100
echo $?
ticks
start sleep 10000
jobs
echo shell remains responsive
```

The second `ticks` value is greater than the first. `sleep 100` returns
zero after at least 100 native BSP timer ticks. The frequency is uncalibrated,
so the duration is not specified in seconds. `start` prints the PID. The
shell stays usable while the child sleeps and `jobs` reports it as running.

Substitute that actual PID for `PID` below.

```text
kill PID 15
wait PID
echo $?
jobs
kill 1 9
echo $?
```

The child exits with status 143 (`128 + 15`), and it disappears from the job
table after `wait`. The unrelated PID is denied. Repeat with `start sleep
10000`, then `kill PID 9` and `wait PID`. The expected status is 137.

```text
start true
jobs
wait
echo $?
start false
wait
echo $?
jobs
```

Completed children retain their exit status until `wait`; the shell polls
and reaps them while idle. The statuses of true and false are 0 and 1. The
final job table should be empty. The signal feature supports default
termination of runnable and timer-sleeping direct children. Signals for
IPC/pipe wait cancellation, catchable handlers and masks are pending.

## 7. Fork, exec and lifecycle

```text
fork hello Ayaan
echo $?
fork false
echo $?
fork missing
echo $?
exec missing
echo $?
exec /system/services/policyd
echo $?
echo shell still alive
```

Fork creates a new independent process which executes the requested program.
The parent shell continues and collects statuses 0, 1 and 127. Failed exec
leaves the shell usable, reporting 127 for a missing executable and 126 for
an unauthorized path.

```text
exec hello Ayaan
```

The shell's own process is replaced; the new image prints the greeting and
exits. Init supervises the original PID and starts a fresh rsh. The welcome
banner appears again. `exec false` and `exit 7` should also return to a fresh
shell. For a continued stress check, issue `run true` and `fork true` repeatedly
for approximately 50 launches, then run `processcheck` again. Each launch must
return to a responsive prompt with no hang or fault. Exact frame reclamation
counts are internal serial diagnostics; a responsive shell is the manual
acceptance check. The automated matrix additionally checks frame-count drift.

## 8. Shared-address-space clone and threads

```text
threadcheck
echo $?
```

The diagnostic creates and joins two threads using separate stack lifetimes,
checks shared memory and the explicitly selected read-only capability, rejects
a conflicting stack and exec while the root is shared, then verifies that
a cloned task can continue after its parent exits. The expected markers are
`shared memory and selected read capability verified` twice, `orphan retained
its shared address space` and `clone and join selftest complete`. The status
is zero. The present model uses local scheduler tasks with explicit grants;
TLS and general thread-group semantics remain pending.

## 9. RAM filesystem

```text
ls /ramfs
echo volatile > /ramfs/iso-guide-volatile
cat /ramfs/iso-guide-volatile
cat /bin/core | cat > /ramfs/iso-guide-elf
wc /ramfs/iso-guide-elf
```

The file is readable immediately and `wc` reports a nonzero byte count for
the copied ELF. `selftest` from section 5 checks a write spanning a page
boundary, zero-filled gaps, a write beyond the quota, and truncation. The
quota is one eighth of usable RAM, subject to available physical frames and
the kernel metadata allocator. It is not necessary to fill the filesystem
with large files to test the quota boundary. After reboot, `ls /ramfs` must
show none of the test files from the previous session.

## 10. Persistent home and disk-backed temporary files

This section requires the optional writable data disk provisioned with the
FHS directories. Confirm they are present before performing writes.

A data partition is only selected automatically when its GPT name is
`serix-data`. On the first boot with an empty named volume, init creates the
home hierarchy (`/home/ayaan`, `/home/bin/ayaan`, `/home/config/ayaan`,
`/home/cache/ayaan`, `/home/data/ayaan`) and `/tmp` on the volume and bind
mounts them; later boots reuse the same directories. Provisioning is
idempotent and never removes existing entries. If `/home` exists as a regular
file, init prints `[init] persistent /home unavailable` and skips the `/home`
bind mount, leaving the volume untouched. `scripts/userland-smoke.py
--provision-only` automates the empty-volume, reboot-idempotence and
conflict cases against a disposable 64 MiB image and finishes with a host
`e2fsck -fn` pass.

Disk-backed `/tmp` is volatile by contract: every boot, init recursively
purges its entries after mounting `/mnt` and before the `/tmp` bind mount,
printing `[init] purged N stale /tmp entries` when it removed anything. The
purge is unconditional, including nested directories, and never touches
`/home`.

```text
ls /mnt
ls /home
ls /home/ayaan
ls /home/bin
ls /home/config
ls /home/cache
ls /home/data
```

The `ayaan` directory appears in each of the four namespace directories. The
same filesystem is accessible via `/mnt/home` and `/mnt/tmp`.

```text
echo persisted > /home/ayaan/iso-guide-persist
cat /mnt/home/ayaan/iso-guide-persist
echo temporary > /tmp/iso-guide-temp
cat /mnt/tmp/iso-guide-temp
echo one > /mnt/iso-guide-ext4
echo two >> /mnt/iso-guide-ext4
cat /mnt/iso-guide-ext4
echo short > /mnt/iso-guide-ext4
cat /mnt/iso-guide-ext4
echo initial > /mnt/serix-selftest
cat /bin/core | cat > /tmp/serix-selftest-copy
selftest data
echo $?
cat /mnt/serix-selftest
```

The `/mnt` aliases contain the writes through `/home` and `/tmp`. The ext4
file has two lines after append and only `short` after truncation. The
optional data diagnostic prints `writable data verified` and `selftest
complete`, returns zero, and changes the dedicated file from `initial` to
`updated`.

```text
reboot
```

After the new prompt appears, check persistence and volatility. The boot log
above the prompt shows `[init] purged N stale /tmp entries` because the
previous session wrote `/tmp/iso-guide-temp`.

```text
cat /home/ayaan/iso-guide-persist
cat /mnt/iso-guide-ext4
ls /tmp
ls /ramfs
```

Expect `persisted` and `short`; `/tmp` and `/ramfs` are both empty: the
disk-backed `/tmp` was purged at boot and `/ramfs` never survives a reboot.
Without a provisioned data volume, `/home` is an empty read-only placeholder,
`/tmp` is volatile, and `/mnt` has no writable data filesystem. In that
configuration test volatile `/tmp` instead of the persistence steps and run
plain `selftest` from section 5.

## 11. Power and final acceptance

```text
clear
echo Ready
shutdown
```

The display clears, `Ready` appears, and shutdown powers off the machine or
ends the virtual machine. Boot again and repeat keyboard and timer checks
in the other firmware mode, if available.

## Coverage and limitations

| Commits in the requested range | Manual coverage |
|---|---|
| `1134d34`, `9372568` | Process launch stress, exit, shell respawn, process diagnostics |
| `9a63e4d`, `23f28dc` | Pipelines, append/truncate, `processcheck`, data storage |
| `0b7fc7c`, `8010010`, `1bc49d9`, `098c85b`, `20a9b91`, `bdf0c1f` | Keyboard qualification, reported input readiness, hotplug, BIOS/UEFI |
| `cb11a68`, `6472af7` | Environment, native utilities, background jobs and waits |
| `561d5b4`, `bcb36ee`, `d4ca1f1`, `dd75803`, `53846c1`, `616f7e7`, `21662a8`, `3d69578` | FHS directories, hardlinks, persistent namespaces and native capability checks |
| `887f224`, `2a7958f`, `4f5e5d9`, `1a04e15` | Service relocation, ext4 operations, persistent home/tmp and RAM filesystem |
| `bd6e2fc`, `77bd847`, `3ce406d`, `df7c03b`, `3281636` | Native exec, ticks/sleep, exit/wait, fork, private memory and child termination |
| `e83b108`, `6537698` and the native clone increment | Booted diagnostics, validated I/O, shared memory and thread join |

Documentation-only and merge commits in the range are covered by the behavior
of their included changes. The normal booted ISO cannot deliberately remove
bootstrap ELFs or inject a faulting executable into its read-only live root.
Recovery from a deliberately damaged payload, actual user exception recovery,
malformed IPC responses, exact frame counts, full-disk failures and forced
interrupt-route masking require the automated disposable fixtures. The manual
checks above exercise the corresponding normal workflows and diagnostic gates.
General thread-group identity, TLS, concurrent VMA mutation, dynamic libraries, package
transactions, a complete multi-user policy system and installed-root migration
are still development work, so there are no acceptance commands for them yet.
