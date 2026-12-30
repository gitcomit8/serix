# Serix on the Galaxy Book5 • M1 through M5

Field guide for Ayaan’s Samsung Galaxy Book5, Core Ultra 5 225U, 16 GB.
Baseline `dev` at `34380e6`, including the Intel BZ probe. The headings describe
**what a pass looks like**. They do not certify that this laptop has passed.

[Download the results sheet](HARDWARE_RESULTS.csv) and save a copy before booting.

**First visit** — [prepare](#prepare), [boot and capture the radio](#first-boot),
[exercise the live system](#live-tests), [check power](#power), then return to Windows.
You can stop there with useful results and no spare disk. For the shortest Wi-Fi
report, collect the first three photos under First boot and the power result.

**Separate visits** — [spare storage](#spare-storage), [alternate images](#alternate-images),
[remaining coverage](#remaining-coverage), [results sheet](#results-sheet).
Keep a phone or printed copy handy. The shell cannot open this guide or take screenshots.

| Label | Where to run it | What to record |
|---|---|---|
| LIVE | Ordinary Serix USB, no Serix data partition | Physical observation at `rsh>` |
| SPARE | Same USB with one dedicated disposable NVMe data volume | Physical persistence and offline checks |
| ALT | Separately built image, explicitly identified below | Only the features that image exposes |
| LAB | Development host with disposable QEMU images or offline files | Separate host evidence |
| BLOCKED | Missing driver, interface or fixture | Missing prerequisite and exact future pass condition |

Use **PASS**, **FAIL**, **BLOCKED** or **NOT RUN** per row. A missing prerequisite is
BLOCKED. A supported test that produces the wrong result is FAIL. Record partial
results separately. A successful boot cannot certify disk durability or Wi-Fi.

Type one line at a time. Omit prompts. Text in backticks is literal unless described
as a variable. Replace PID with the number printed for your own job. Run `echo $?`
immediately after the command being scored. If the shell restarts unexpectedly,
its new status cannot prove the previous command succeeded. Serial-only lines such
as `[reap]` may be absent from the panel. Do not require them for visual checks.

## Prepare

### P1 · Windows and recovery media are accounted for before firmware changes

1. Back up important files and verify you can open the backup elsewhere. Have
   Windows recovery media available. Use AC power and save all work.
2. If Windows device encryption or BitLocker is active, verify access to the
   [recovery key from another device](https://support.microsoft.com/en-us/windows/security/encryption/back-up-your-bitlocker-recovery-key).
   Boot configuration changes can trigger recovery. Stop if you cannot recover.
   Never put the key in a photo, issue or test log.
3. Photograph existing boot order and Secure Boot state privately. Leave TPM,
   storage mode, VMD/RAID, firmware keys and Windows partitions alone. Do not
   clear keys, disable disk encryption or change controller mode for these tests.
4. Use a blank expendable USB drive for the ISO. Remove other removable storage,
   docks and memory cards. Keep a simple wired USB keyboard available. A hub
   and wired mouse are useful later. The first boot should use direct ports.
5. The kernel initializes real storage controllers. A live image provides no
   hardware write protection for internal disks. If the machine must remain
   completely untouched, isolate valuable storage or use a sacrificial machine.

### P2 · M2.1 • The inventory identifies the exact machine, firmware and disks

In Windows PowerShell, collect these locally. Record the exact model code from
the label if Windows reports only a family name. Compare disk numbers, model,
capacity and serial privately before and after inserting the test USB.

```powershell
Get-CimInstance Win32_ComputerSystem | Format-List Manufacturer,Model,TotalPhysicalMemory
Get-CimInstance Win32_Processor | Format-List Name,NumberOfCores,NumberOfLogicalProcessors
Get-CimInstance Win32_BIOS | Format-List SMBIOSBIOSVersion,ReleaseDate
Get-Disk | Format-Table Number,FriendlyName,SerialNumber,BusType,Size,IsBoot,IsSystem
Get-Partition | Format-Table DiskNumber,PartitionNumber,DriveLetter,Type,Size
Get-NetAdapter -Physical | Format-Table Name,InterfaceDescription,Status
```

In `msinfo32`, record BIOS Mode and Secure Boot State. In Device Manager record
controllers for storage, USB, display, keyboard, touchpad, battery and Wi-Fi.
For Wi-Fi choose Properties → Details → Hardware Ids. The reported first line is
`PCI\VEN_8086&DEV_7740&SUBSYS_60748086&REV_00`. Record whether you used a dock,
the port locations and the keyboard model. Redact serial numbers, usernames,
network names, MAC addresses and recovery information before sharing.

**Storage stop condition.** Windows drive letters and volume labels do not prove
the GPT partition name. Check the partition layout on a trusted Linux live or
maintenance host if uncertain. This command only lists devices.

```sh
lsblk -o NAME,MODEL,SERIAL,SIZE,TYPE,TRAN,LOG-SEC,FSTYPE,PARTLABEL,MOUNTPOINTS
```

For LIVE there must be no accessible valuable partition named `serix-data`.
Serix can select the first compatible partition with this GPT name automatically,
replay recovery records, create directories and recursively purge its disk-backed
`tmp` **during startup**. Do not wait for the prompt to check. If such a volume
exists, disconnect it or stop. Use the stock live entry without a `serix.data=`
override. Never point that option at a Windows partition.

### P3 · The selected ISO has a recorded digest and the USB matches the image

On the development host, use the ordinary `serix.iso`. For the existing build
tested for this guide, the size was 105492480 bytes and SHA-256 was
`ed747cf50325d3ffcb59a8410b7bce8d469205933b8766626538b97031b936c8`.
A rebuild can change the digest. Record a new baseline for each image.

```sh
git branch --show-current
git rev-parse HEAD
git status --short
sha256sum serix.iso
```

If rebuilding, use a fresh shell without test, account or update overrides.
Follow [build prerequisites](../README.md) and run `make iso`. The default build
refreshes external rsh. Record `git -C target/build/rsh rev-parse HEAD` or the
provenance of your explicit `RSH_BIN`. The reference shell was external `327b168`.
Keep the original ISO and its digest separate from later test images.

1. After copying to Windows, run `Get-FileHash .\serix.iso -Algorithm SHA256`
   in PowerShell. The hexadecimal value must match the source, ignoring case.
2. In a raw-image writer such as balenaEtcher select the ISO and verify the
   **USB model and capacity** against P2. Writing erases the selected target.
   Stop if there is any ambiguity. Flash and let validation finish. If using
   Rufus with an image-mode choice, choose DD image mode. Copying the ISO as
   a file onto a formatted stick does not produce the required layout.
3. Require successful verification. If your writer lacks validation, reinsert
   the unmounted stick on Linux and compare the ISO-length prefix. Set USB to
   the verified whole USB device path under /dev/disk/by-id, without a partition suffix.
   This comparison reads both files. A matching prefix prints nothing and exits 0.

```sh
sudo cmp -n "$(stat -c %s serix.iso)" serix.iso "${USB:?set verified USB path}"
echo $?
```

Cancel any Windows invitation to format or repair the USB. Eject it safely.
Never flash `data.img`, `payload.img` or a test installer as the live USB.

## First boot

### B1 · M2.2 • The internal display reaches a readable, interactive `rsh>`

1. Shut Windows down fully. Insert only the live USB. Power on and immediately
   tap F10 repeatedly. If necessary try holding F10 immediately after power-on.
   See [Samsung’s USB boot procedure](https://www.samsung.com/us/support/answer/ANS10002820/).
   Select the UEFI entry for that USB from the one-time menu.
2. If the USB is missing, retry a direct port and recheck the write. If firmware
   rejects the image, record the exact error. Only on an authorized machine,
   with recovery prepared, temporarily turn off Secure Boot if necessary.
   Record the change and restore it after testing. Stop if firmware policy forbids it.
3. Look for `Serix Live` in Limine. The menu may time out after three seconds.
   Let the default entry boot. Start a timer. Photograph the last readable line
   if progress stops. At 120 seconds without a prompt, record a timeout for this run.
4. **Photo 1** — whole panel, including the bottom line. Expect legible text,
   a shell banner and `rsh>`. Type the two commands below and require a new
   prompt after each. The echoed input alone does not count.

```text
echo GalaxyBook5
run hello Ayaan
```

Expect separate output lines `GalaxyBook5` and `Hello, Ayaan! argc=2`.
A recovery kernel shell, login prompt, endless restart, panic, garbled display
or inability to type is a different outcome. Record boot and input separately.

If serial is available, look for `[init] payload /dev/live`, `[init] ext4d ready`,
`/dev/live2 -> / (read-only)`, `[init] policy applied (3 rules)` and
`[init] no data disk, continuing`. The three-rule count belongs to this build.
An unexpected persistent mount or purge means stop all write tests.

### B2 · M5.12 inventory • The panel shows `8086:7740`, `8086:6074` and both BZ registers

Run this early, before other output scrolls it away. **Photo 2** — include the
command, the complete PCI line, the following line and the returned prompt.

```text
cat /proc/serix/network
```

Expected shape on the reported Galaxy Book5, with placeholders for unknown values:

```text
BB:DD.F class=0280 id=8086:7740 sub=8086:6074 rev=00
Intel BZ hw_rev=HHHHHHHH rf_id=RRRRRRRR
```

The bus address varies. Both register fields must be eight hexadecimal digits
and neither may be `00000000` or `ffffffff`. Windows lists the subsystem device
before its vendor. Serix displays vendor first. Keep the leading zeros.

| Observation | Interpretation and next action |
|---|---|
| Exact PCI line plus valid register values | Identification passed. Save both lines for firmware matching. |
| `Intel BZ probe skipped: PCI memory decoding disabled` | PCI match only. Record the message and firmware version. Leave PCI settings alone. |
| `invalid BAR0`, `hardware revision unavailable` or `radio ID unavailable` | Register probe incomplete. Photograph the full reason. |
| Different class, revision or IDs | Record every controller line. The probe deliberately requires an exact match. |
| `No PCI network controllers detected` | Inventory ran without finding a matching network function. Compare P2. |
| Missing file or command | Verify ISO digest and shell image. Capture the error. |

The probe reads two registers without enabling the device. It loads no firmware
and cannot associate with an access point. **Leave M5.12 open even on a perfect match.**

### B3 · M1 and M2.1 • Live partitions appear and each detected NVMe has a device node

```text
ls /dev
ls /mnt
ls /ubin
ls /system/services
ls /usr/bin
```

**Photo 3** — capture `ls /dev` and `ls /mnt`. Expect `live`, `live1`, `live2`;
a detected namespace looks like `nvme0n1`, with partitions such as `nvme0n1p1`.
Compare the number of drives and partitions with P2. If the expected SSD is
missing, report storage discovery separately. Firmware loading the USB does
not demonstrate a working USB mass-storage driver. For LIVE, `/mnt` should
have no data files. Expect `selftest`, `edit`, `sync`, `wc` and `ticks` in
`/ubin`, `policyd` in services and `rsh` under `/usr/bin`.

## Live tests

Use the ordinary image, without any data disk. Start with a fresh boot. Only use
the example scratch names if they are free. Take a photo of each final marker
before typing the next command. Prefer a short video for reconnect and power tests.

### L1 · M2.2–2.3 • Each keyboard prints exactly one copy of every character

1. Disconnect the external keyboard. On the built-in keyboard type the lines
   below. On the first line type an extra character, remove it with Backspace,
   then press Enter. Try both Shift keys and toggle Caps Lock twice.
2. Repeat with a simple wired keyboard connected directly. Hold a key briefly,
   release it, then type a fresh command. Check for stuck modifiers and repeats.
3. At an idle prompt disconnect **only the keyboard**, wait five seconds,
   reconnect to the same port, wait for enumeration and type `echo Reconnected`.
   Repeat on another port. Record port and time to first working input.
4. Repeat through a USB hub with only the keyboard attached. Unplug and replug
   the keyboard at the hub. Record whether the hub itself needed reconnecting.

```text
echo KeyboardOK 1234567890
echo ABC xyz
echo abcdefghijklmnopqrstuvwxyzabcdefghijklmnopqrstuvwxyz
ls /ubin | cat
```

Expect the three exact strings after `echo`, then a list containing `selftest`
and `edit`. After reconnect expect `Reconnected` exactly once and another prompt.
No lost first key, repeated Enter, doubled letters or frozen console. Score each
path separately. Direct xHCI success leaves the hub requirement open. If the
built-in keyboard fails, continue using the direct keyboard and record both results.
The serial `[input]` counts are clues. Only typed output proves input works.

### L2 · M2.4–2.5 • Pointer motion, clicks and power-source changes are observable

**BLOCKED on this image.** The text console has no validated pointer event
viewer or battery readout. Do not infer a pass from a mouse LED or a charge LED.
Record the Windows baseline separately. For a future image with diagnostics:

- Move a wired mouse left, right, up and down. Record matching axes and directions.
  Press and release each button once. Require one down and one up per button.
  Reconnect and repeat without a stuck button. Test the touchpad separately.
- With a healthy charged battery and no disk writes underway, record percentage,
  power source and charging state on AC. Disconnect only the charger, observe
  battery power, reconnect and observe AC again. Compare with Windows readings
  taken close in time. A full battery can remain on AC without charging.
  If AC loss threatens power, skip this test.

### L3 · M1 baseline and M4.10 • The live root rejects writes and RAM files round-trip

```text
pwd
ls -i /bin
ls -i /ubin
ls -i /system/bin
echo hello world > /tmp/words
cat /tmp/words
wc /tmp/words
echo second >> /tmp/words
wc /tmp/words
echo short > /tmp/words
cat /tmp/words
wc /tmp/words
echo transient > /ramfs/guide
cat /ramfs/guide
echo no > /bin/guide-denied
echo $?
ls /bin
```

Expect `/` initially. Compare the inode of `core` across the three directories.
The counts are **`1 2 12`**, **`2 3 19`**, **`1 1 6`**, including newlines.
The last read of words prints only `short`. The RAM file prints `transient`.
The final redirection must fail with `redirection failed` and a nonzero status.
No `guide-denied` entry should appear. If the write succeeds, stop and check
the selected image and mounts. These tests say nothing about NVMe persistence.

### L4 · M3.9 and M4.2–4.3 • Both self-tests finish with their markers and status 0

The copy command is required. It supplies a complete ELF for the byte comparison.
Do not display the binary with an unredirected `cat`.

```text
cat /bin/core | cat > /tmp/serix-selftest-copy
echo $?
selftest
echo $?
processcheck
echo $?
```

Require three zeros and these lines in order within their respective commands.
The diagnostics deliberately try forbidden operations. Serial `[deny]` lines
are expected in this test.

```text
[probe] directory and duplicate handles verified
[probe] bounded ramfs growth, zero fill and truncation verified
[probe] pipeline bytes verified
[probe] read-only root and restricted admin verified
[probe] selftest complete
```

```text
[fork] child inherited only selected rights
[fork] private VM, child status and shared descriptor cursor verified
[probe] inherited descriptor authority verified
[probe] spawn descriptor cursor and process selftest complete
```

This checks restricted handles, stale tokens, selected inheritance, child memory
and file cursor behavior. Close-on-exec and the full portability checks have a
separate fixture below. A panic or a fresh welcome banner during a diagnostic
is a failure even if an interactive prompt comes back.

### L5 · M3.2 and M4.6–4.7 • Both joins finish and an orphan retains shared memory

```text
threadcheck
echo $?
```

Expect `[thread] shared memory and selected read capability verified` twice,
`[thread] orphan retained its shared address space`, then
`[thread] clone and join selftest complete` and `0`. Two rejected overlapping
stacks in serial diagnostics are intentional. The separate M4 fixture checks
distinct thread words and a page shared across fork.

### L6 · M3.3, M3.9 and M4.3 • Failed launches return 126 or 127 and the parent still works

```text
run hello Ayaan
echo $?
run missing
echo $?
run /system/services/policyd
echo $?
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

In order expect **0, 127, 126, 0, 1, 127, 127, 126**. The greetings say
`Hello, Ayaan! argc=2`. Missing programs report `not found`. Restricted paths
report `permission denied`. The same shell prints `shell still alive` without
a new banner. An unauthorized daemon must never start.

### L7 · M3.5 and M3.9 • Ticks advance, background jobs finish once and signals return 143 or 137

```text
ticks
sleep 100
echo $?
ticks
start false
wait
echo $?
jobs
```

The second number is at least 100 ticks beyond the first. The sleep status is
0. Ticks are not seconds. Expect `started false (pid N)`, `N exited 1`, `1`,
then `no jobs`. Next type the following, replacing PID before each submission.

```text
start sleep 10000
jobs
echo awake
kill PID 15
wait PID
echo $?
wait PID
```

While the job is live expect `running` and `awake`. The first wait reports
`PID exited 143`, followed by `143`. A second wait reports `unknown job`.
Repeat with a fresh sleeping child and signal 9 for `137`. If it finished
naturally first, repeat with a longer sleep. Never target init or a guessed PID.
A working timer alone cannot establish remote CPU wakeup correctness.

### L8 · M4.10 • Pipelines preserve bytes, report errors and accept the next command

```text
echo hello world > /tmp/words
cat < /tmp/words | wc
echo ready | cat | cat
echo ok 2> /tmp/stderr
wc /tmp/stderr
false || echo recovery
echo hi | | cat
echo hi >
echo hi | missing
echo $?
echo recovered
```

Expect `1 2 12`, `ready`, `ok`, `0 0 0` and `recovery`. Then expect
`empty pipeline stage`, `expected redirection file`, a missing command error,
`127` and `recovered`. A prompt must return after each malformed command.

### L9 · M4.11 • The editor warns before discarding changes and reopens eight saved bytes

Use a fresh file. Type `edit /tmp/demo.rs` at `rsh>`. At `edit>` enter:

```text
a old
a fn main
d 1
q
w
q
```

The first quit reports `unsaved changes` and stays in the editor. Writing reports
`wrote 8 bytes`. The second quit returns to rsh. Run `edit /tmp/demo.rs` again.
Type `p` and expect `1 fn main`. Type `q`, then `cat /tmp/demo.rs` at rsh.
Expect only `fn main`. Run `edit /bin/core` and expect
`expected a readable UTF-8 file`. The editor truncates in place when saving.
Keep tests to scratch files. A successful reopen within one boot proves editing,
not reboot persistence.

### L10 · M3.1–3.3 and M3.9 • Fifty launches return fifty greetings without shell restarts

Start a fresh LIVE boot for comparable counts. Run `run hello Ayaan` **50 times**
as separate foreground commands. Tally five sets of ten on paper. Every run must
return the same greeting and prompt. Repeat `processcheck` at the end. Require
its completion marker and status 0. Record elapsed time, freezes and restarts.

With a working serial capture, compare the post-exit `[reap]` rows for those
50 commands only. Record min/max `free_frames`, first/last `stack_va`, `cached`,
`fds`, `io` and daemon restart count. Require a spread of at most four frames,
no growth in reserved stack bytes or descriptors, stable cache, zero outstanding
I/O and no unexpected restarts. Compare within the same boot and workload.
The QEMU reference counts are not laptop targets. Without serial data mark
the visible launch result separately and leave numerical reclamation unverified.

### L11 · M3.9 • Replacing and exiting the shell each bring back one usable prompt

Run `exec hello Ayaan` by itself. Expect the greeting and a new shell banner.
Run `exit 7` from the new prompt. Expect `[init] rsh exited 7, restarting`,
then a fresh banner and `rsh>`. Type `echo back` and expect `back`.
Repeated unsolicited restarts fail this test. This exercises shell supervision.
The policyd timeout and restart check is separate.

## Power

### W1 · M2.6 • Shutdown turns the machine off, cold boot succeeds and reboot restarts it

Use LIVE first. Keep the USB inserted until each power transition finishes.

1. Type `clear`, then `echo Ready`. Old console text disappears and `Ready`
   is readable. Type `echo beforeboot > /tmp/rebootcheck`.
2. Type `shutdown`. Record time to actual power-off. Confirm the laptop
   powers down rather than simply blanking the display. A charging LED can
   remain lit. A frozen last line or immediate restart fails shutdown.
3. Turn it on with the power button. Use F10 to select the same USB. Expect
   `rsh>` and working input. Run `ls /tmp` and `ls /ramfs`. The old test
   files must be absent in this live-only configuration.
4. Type `reboot`. The firmware logo or boot menu should return without a
   power-button press. Select the USB again. Expect `rsh>` and
   `echo rebooted` printing `rebooted`. Windows starting automatically
   demonstrates a reset but leaves the return-to-Serix check incomplete.
5. Shut down again and remove the USB when powered off. Restore any changed
   firmware settings, then boot Windows normally. Verify the original boot
   target, security state and disk layout. If prompted for recovery, use the
   matching private key through Windows recovery. Never format a missing volume.

If the system hangs, photograph the screen and note the last command and elapsed
time. Do not repeatedly force resets or pull storage during a write. If forced
power-off is unavoidable, record an unclean stop. Preserve any disposable data
volume for offline inspection before booting it again.
## Spare storage

### S1 · M1 setup • A fresh 62 MiB test partition matches the Serix fixture byte for byte

**SPARE only. Skip this entire section if the Windows SSD is your only drive.**
Use a sacrificial, supported NVMe device with 512-byte logical sectors. Prefer a
lab system with all valuable drives physically absent. If that is another machine,
label its results separately. An ordinary USB-to-NVMe enclosure presents a USB
device and cannot establish native NVMe support. Do not dismantle a laptop to
follow this guide. Use a service technician or a separate lab machine if needed.

The following prepares a data volume, **not a bootable installation**. On Linux
in the repository root, generate a new regular file. The new directory matters
because `make data` preserves an existing image.

```sh
work=$(mktemp -d)
printf '%s\n' "$work"
make data DATA_IMG="$work/data.img"
sfdisk --dump "$work/data.img"
dd if="$work/data.img" of="$work/serix-part.img" bs=512 skip=2048 count=126976 status=none
stat -c %s "$work/serix-part.img"
head -c 8 "$work/serix-part.img"
e2fsck -fn "$work/serix-part.img"
echo $?
```

Expect GPT partition 1 starting at sector 2048, size 126976 sectors, named
`serix-data`. The extracted file is **65011712 bytes**. The first eight bytes
are `SERIXTX1`. Require e2fsck exit 0. The filesystem occupies 62464 blocks of
1024 bytes each. The remaining 1 MiB is reserved for recovery. Do not resize it.
Copy the partition image and its SHA-256 digest off the disposable drive.

On an isolated maintenance host with a **blank sacrificial drive**:

1. Use P2 to identify it by model, serial, bus and capacity. Confirm 512-byte
   logical sectors and no mounted partitions. If identity is uncertain, stop.
2. In a graphical partition editor select that blank drive. Creating a GPT
   destroys its old layout. Create one **unformatted** 62 MiB Linux filesystem
   partition starting at 1 MiB. Set its GPT partition name to `serix-data`.
   Apply only after confirming the drive again. Do not use a filesystem label
   in place of the partition name.
3. With the partition unmounted, use a partition-image restore tool such as
   GNOME Disks → select the partition → gear menu → Restore Partition Image.
   Choose `serix-part.img`. Verify the destination is exactly 65011712 bytes.
   Stop if the tool offers only whole-disk restore. Never restore the extracted
   file to a whole disk. Prevent automatic mounting after the restore.
4. Set PART in this Linux shell to the verified **partition** by-id path ending
   in `-part1`. Read back and check all bytes. Each check must succeed.

```sh
lsblk -o PATH,PKNAME,SIZE,LOG-SEC,PARTLABEL,MOUNTPOINTS "${PART:?set verified partition}"
sudo blockdev --getsize64 "$PART"
sudo cmp -n 65011712 "$work/serix-part.img" "$PART"
echo $?
```

Require the exact byte count, name and no mount point. The comparison should be
silent with status 0. Save the original image and results on separate storage.
Power off before changing internal hardware. Do not hot-unplug an NVMe drive.

### S2 · M1.2 • Home and temporary paths resolve to the disposable volume

Boot the ordinary USB with that one disposable volume accessible. At `rsh>`:

```text
ls /dev
ls /mnt
ls /home
ls /home/ayaan
ls /home/config
ls /home/cache
ls /home/data
ls /home/bin
```

Require `home` and `tmp` under `/mnt`. The four final directories should each
contain `ayaan`. If serial is available, confirm the intended NVMe partition
mounted at `/mnt`, then `/mnt/home -> /home` and `/mnt/tmp -> /tmp`.
If an unexpected disk appears, the volume is unavailable, or you see a
read-only or recovery error, stop. Do not create substitute directories by hand.

### S3 · M1.2 • FSYNC returns 0 and the home alias reads `persisted` then `synced`

Use a fresh fixture. The commands overwrite the named scratch files.

```text
echo persisted > /home/ayaan/probe
sync >> /home/ayaan/probe
echo $?
cat /mnt/home/ayaan/probe
echo temporary > /tmp/test
cat /mnt/tmp/test
echo one > /mnt/guide
echo two >> /mnt/guide
cat /mnt/guide
echo short > /mnt/guide
cat /mnt/guide
```

Expect status `0`, exactly two home lines `persisted` and `synced`, the temporary
line `temporary`, two lines `one` and `two`, then only `short`. Here `sync` calls
FSYNC on its redirected output descriptor **before** printing `synced`. The
earlier `persisted` line is the FSYNC target. This command does not flush all
disks. Never substitute `>` for `>>` on the sync line.

### S4 · M1.2 • The writable self-test reports success and changes the dedicated file

```text
echo initial > /mnt/serix-selftest
cat /bin/core | cat > /tmp/serix-selftest-copy
selftest data
echo $?
cat /mnt/serix-selftest
```

Expect `[probe] writable data verified`, `[probe] selftest complete`, status
`0` and the text `updated`. If only the ordinary self-test marker appears,
the writable check has not passed.

### S5 · M1.2 • Two boots preserve home data and remove temporary files

Run `reboot`, select the same live USB and check **before rerunning S3 or S4**:

```text
cat /home/ayaan/probe
cat /mnt/home/ayaan/probe
cat /mnt/guide
cat /mnt/serix-selftest
ls /tmp
ls /mnt/tmp
```

Both probe reads must print the same two lines. Expect `short` and `updated`.
Neither temporary directory should contain `test` or `serix-selftest-copy`.
Serial may show `[init] purged N stale /tmp entries` on the first reboot.
Now shut down normally, cold boot and read again. Require identical persistent
contents. Two orderly boots do not simulate a crash. Never interrupt power
to create a failure on the laptop.

### S6 · M1.7 • Offline copies compare equal and the filesystem checker exits 0

Shut down Serix. On the maintenance host identify the same partition again
and ensure it is unmounted. Use a fresh directory on separate storage. Set PART
again if the device path changed. The only output of the copy below is a file.

```sh
check=$(mktemp -d)
lsblk -o NAME,SIZE,PARTLABEL,MOUNTPOINTS "${PART:?set verified partition}"
sudo blockdev --getsize64 "$PART"
sudo dd if="$PART" bs=1M count=62 status=none > "$check/after.img"
stat -c %s "$check/after.img"
sha256sum "$check/after.img" > "$check/original.sha256"
python3 scripts/ext4-offline.py backup "$check/after.img" "$check/backup.img"
python3 scripts/ext4-offline.py restore "$check/backup.img" "$check/restored.img"
cmp "$check/after.img" "$check/restored.img"
echo $?
e2fsck -fn "$check/restored.img"
echo $?
debugfs -R 'cat /home/ayaan/probe' "$check/restored.img"
sha256sum -c "$check/original.sha256"
```

Stop unless the partition size is 65011712 before copying and the file size matches afterward. Require successful backup and
restore, both zeros, the two expected lines, and `OK` on the final digest check.
If a pending transaction is reported, keep the original untouched. Replay a
private copy in a disposable fixture. Do not run a repair on the physical source.
The controlled corruption part of M1.7 belongs to the lab section.

## Alternate images

Use a separate labeled USB for each image or reverify every rewrite. Preserve a
known-good LIVE USB. Alternate builds can replace staging files used by other
tests. Build them sequentially on Linux from the repository root. Keep test-only
flags out of the normal ISO. Do not boot any NVMe fault-injection kernel on
physical storage.

### A1 · M4.4–4.5 • The workspace shell stops and resumes a job and Ctrl-C returns the terminal

**ALT, no data disk.** The default external shell and workspace shell differ.
Build the workspace shell separately and use its binary as the ISO shell.

```sh
cargo build -p rsh --release
make iso ISO=target/jobs.iso ISO_ROOT=target/jobs-stage \
  RSH_BIN="$PWD/target/x86_64-unknown-none/release/rsh"
sha256sum target/jobs.iso
```

Write `target/jobs.iso` using P3. At `rsh>` start a long sleep. Replace PID
with the returned number. Type the first stop promptly.

```text
start sleep 3000
stop PID
stop PID
echo stillalive
jobs
wait PID
cont PID
wait PID
```

Expect `PID stopped` twice, `stillalive`, `PID stopped sleep`, a request to
`resume the stopped job`, `PID continued` and eventually `PID exited 0`.
A job that finished before the first stop needs a new trial.

Run `sleep 50000 | cat`. While it is running press **Ctrl-C** once. Expect the
prompt back promptly. Type `echo hello | cat > /tmp/result` and then
`cat /tmp/result`. Expect `hello` once. Serial should show both pipeline
children exiting with status 130 and two corresponding reap records. Repeat
with a directly connected keyboard. If only the prompt is visible, record
terminal recovery and leave child-status verification to the lab.

### A2 · M5.9–5.10 • Alice and Bob can each read only their own note and verify their own secret

**ALT, disposable storage only.** The ordinary live image has no account login.
Use the automated account test below first. The restricted session provides
`logout` but has no normal shell power command. Only use an isolated physical
test rig with a known safe shutdown procedure. Otherwise keep this run in QEMU.
Do not provision a real password, Wi-Fi key or service credential.

For manual testing, prepare a new S1 volume dedicated to accounts. On a private
Linux terminal create two random **test** keys in a protected temporary directory.
Keep this directory outside the repository. Do not photograph the keys.

```sh
umask 077
acct=$(mktemp -d)
python3 - "$acct" <<'PY'
import hashlib, pathlib, secrets, sys
root = pathlib.Path(sys.argv[1])
with (root / "accounts").open("xb") as records:
    for name in ("alice", "bob"):
        key = secrets.token_hex(16)
        (root / name).write_text(key + "\n")
        user = name.encode().ljust(16, b"\0")
        records.write(user + hashlib.sha256(b"serix-login-v1" + user + key.encode()).digest())
PY
SERIX_ACCOUNTS="$acct/accounts" make iso ISO=target/accounts.iso ISO_ROOT=target/accounts-stage
sha256sum target/accounts.iso
```

Only the binary manifest goes into the image. Read each corresponding key file
privately when needed. Boot `target/accounts.iso` on the isolated rig. Require
`login>` followed by `access key>` after entering a name. Input can be hidden.
`Login unavailable` or `Home unavailable` blocks the test. Never copy test keys
into a public report. Use distinct disposable values for the credential prompts.

1. Enter `alice` with Bob’s key. Expect `Login denied` and a new login prompt.
2. Log in as Alice using her key. Require `Logged in as alice` and `home>`.
   Run `whoami`, `put note aliceonly`, `cat note`. Expect `alice`, `Saved`,
   `aliceonly`. Run `store`, type Alice’s test value at `credential>`, then
   `verify` with the same value. Each reports `Credential OK` without echoing
   the secret. Run `logout`. Expect `login>`.
3. Repeat as Bob using `bobonly` and a different test value. Run `verify`
   with Alice’s value. Require `Credential denied`. While still Bob, try:

```text
cat ../alice/note
cat /mnt/users/alice/note
cat ../alice/.credential
put ../alice/note bad
```

4. Require `Denied` four times. Log out, sign back in as Alice and confirm
   `cat note` still gives `aliceonly`. Repeat the four attempts substituting
   `bob` for `alice`. Verify Bob’s value is rejected by Alice. Log back in as
   Bob to confirm his note also survived unchanged.
5. After an orderly restart using the same image and disk, repeat the reads
   and verification without storing anything again. Require the same results.
   No secret should appear in the log. Keep the test keys until this is done,
   then retire them and the fixture. Plain home files are not encrypted. Access
   to a different boot image or the underlying disk bypasses session isolation.
## Remaining coverage

Each row names the evidence needed to move a physical check to PASS. Record
a lab pass in its own column. Never attach host block devices, personal VM
images or pass-through controllers to the fault tests. Use the scripts as shipped
with temporary files. Do not connect a laptop SSD to an installer fixture.

### R1 · M2.7–2.10 • An installed system boots without USB and both upgrade paths preserve hashes

**BLOCKED on the Galaxy Book5.** The current update harness prepares a private
VirtIO disk with the host. It does not install the live USB onto a laptop NVMe.
Keep the live USB for recovery. Do not copy the ISO onto your internal SSD.
Once a supported installer and boot slots exist, use this order on a spare disk.

| Goal | Procedure and required verification |
|---|---|
| 2.7 | Record spare drive identity. Install from USB to that drive alone. Power off, remove the USB, cold boot twice. Require the installed build identifier, working input and a persistent test file on both boots. |
| 2.8 | Select the known-good fallback in the installed boot menu. Require its distinct version and a usable prompt. Boot the recovery USB independently and verify it still reaches B1. |
| 2.9 | Save text and binary files under the test home. Make an offline copy and record SHA-256 for each file. Install a valid signed trial on the inactive slot. Boot it without USB. Verify the new identifier and compare both files against the original hashes. |
| 2.10 | With a verified backup and recovery path, use a purpose-built signed unbootable test release on the inactive slot. Select the last known-good entry. Require the old identifier, matching home hashes, clean offline filesystem check and another successful cold boot. |

For an offline raw partition copy from S6, extract each file using
`debugfs -R 'dump /home/ayaan/probe before-probe' before.img`. Repeat with
`after.img` and a different output name. Require identical hashes from
`sha256sum before-probe after-probe`. Compare file contents, since ordinary
filesystem metadata changes can alter a whole-image hash.

### R2 · M1.1–1.8 • Injected failures leave the peer usable and recover only valid states

**LAB.** Use a clean build directory with the repository prerequisites, QEMU,
Python 3, binutils, e2fsprogs, util-linux and the pinned Rust toolchain. Preserve
the normal ISO separately. Run commands individually and stop at a nonzero exit.
Save stdout and stderr with each script name. The grants image is temporary.

```sh
lab=$(mktemp -d)
SERIX_TEST_GRANTS=1 make iso data
cp serix.iso "$lab/grants.iso"
python3 scripts/low-space-smoke.py
python3 scripts/userland-smoke.py --inheritance-only
make iso
python3 scripts/metadata-crash-smoke.py "$lab/grants.iso" serix.iso
python3 scripts/redo-smoke.py
python3 scripts/redo-malformed-smoke.py
python3 scripts/extent-smoke.py
python3 scripts/journal-smoke.py --guest
python3 scripts/nvme-smoke.py
```

| Goal | Required success evidence |
|---|---|
| 1.1 | NVMe passes all 14 cases across 512-byte and 4096-byte LBAs. During late completion, retries, exhausted reads, write errors and failed flushes, the peer stays usable. Its changed bytes survive reboot. |
| 1.2 | FSYNC succeeds. Previously written bytes survive reboot. Use S3–S5 for the physical counterpart. |
| 1.3 | Nine metadata operations each have two interruption points. All 18 recovered ext4 regions match clean references, pass offline checks and survive a second recovery. Never pull the laptop power cable for this. |
| 1.4 | With three blocks free, permitted operations succeed, the rejected rename leaves the source intact and the free count returns to baseline after two boots. |
| 1.5 | The 420-extent sparse file truncates successfully. Invalid depth, zero length and duplicate physical references are refused with byte-identical damaged partitions. |
| 1.6 | Excess count, bad checksum, reserved, out-of-range or duplicate targets and invalid geometry each fail twice. The image stays unchanged. |
| 1.7 | The restored copy boots. Repair of a deliberately damaged **copy** yields a clean e2fsck result while the source digest remains unchanged. Never run repair in place. |
| 1.8 | Linux internal journals at 1, 2 and 4 KiB replay correctly. Interrupted recovery resumes. Malformed journals are refused. Recovered journaled volumes mount read-only. |

### R3 · M3.1–3.10 • Cleanup counts stabilize and the test daemon restarts exactly once

**LAB.** The timed faults need special builds and serial evidence. Run from the
repository root in the same shell or create a new lab directory.

```sh
lab=$(mktemp -d)
SERIX_TEST_POLICY_EXIT=1 SERIX_TEST_SMP=1 make iso ISO="$lab/recovery.iso"
python3 scripts/userland-smoke.py --policy-recovery "$lab/recovery.iso"
make iso data
scripts/boot-smoke.sh serix.iso "$lab/boot.log" 120
python3 scripts/userland-smoke.py --reliability
python3 scripts/userland-smoke.py
python3 scripts/userland-smoke.py --usb-keyboard-only
python3 scripts/userland-smoke.py --usb-uefi-only
```

| Goal | Required success evidence |
|---|---|
| 3.1, 3.3 | Fifty launches on each of one and four virtual CPUs meet L10 bounds. Each configuration is measured independently. |
| 3.2 | Both owner exit orders pass. The first exit retains shared frames and the last releases them. Overlapping stacks fail cleanly. |
| 3.4 | In the four-CPU build all three peers acknowledge kicks and flushes before each of five private image releases. |
| 3.5, 3.6 | A worker completes 64 alternating slices on APs 1 and 2 with timer accounting, no missed wakeups and successful lookups while live. Lookup fails after removal. This covers cooperative kernel handoff only. |
| 3.7, 3.10 | The test policy server withholds a reply for 1024 polls, exits 42 and leaves one stale reply. Init drains it, starts one replacement, confirms policy and runs four more commands. No restart loop. |
| 3.8 | Inspect the R2 NVMe late-completion cases. DMA remains owned while completion is uncertain. After confirmed completion a fresh read succeeds and outstanding I/O returns to zero. |
| 3.9 | Failed exec, invalid stacks, terminated children and shell replacement all permit later launches with stable counts. The ordinary suite also checks missing payload recovery, mount isolation and daemon failure before readiness. |

### R4 · M3.11 • Overnight work completes and another user can still start programs

**BLOCKED for full acceptance.** A machine idling overnight does not exercise
the proposed workload. Once native build tools, instrumented fault controls
and repeatable sampling are available, record start/end times, CPU count,
workload revision and sampling interval. Run simultaneous clean builds, file
creation and verification, controlled memory pressure and supervised service
failures on disposable storage. Record baseline, worst and final frame, stack,
handle, I/O and restart counts. Require no hang, corruption or unexpected
restart, L10 cleanup bounds for the repeated launch subset and a successful
fresh launch by the other account. Publish the counts with any deviations.

### R5 · M4.1–4.12 • Application tests cover inheritance, terminal control, sharing and editing

**LAB plus LIVE and ALT.** Review [the application requirements](APPLICATIONS.md)
for M4.1. Record a daily task list and the browser’s memory, graphics, IPC and
isolation requirements. That document is the deliverable. There is no browser
acceptance test in the current live shell.

```sh
make iso data
cargo build -p rsh --release
python3 scripts/portability-smoke.py
```

| Goal | Required success evidence |
|---|---|
| 4.2, 4.3 | Two fixture iterations per CPU configuration. Fork rejects expanded rights, failed exec keeps usable handles and successful exec reports `exec closed only marked descriptor`. R2 also tests explicit inheritance and stale handles. |
| 4.4, 4.5 | A1 passes with keyboard input. Both interrupted foreground processes are reaped. The stopped job resumes and exits normally. |
| 4.6 | The fixture reports `two thread words`. Both threads retain distinct values and join. This is one word per task. |
| 4.7 | `shared page survived child exit` appears. Scope is one aligned 4 KiB page. |
| 4.8 | BLOCKED. When a port requires a shared library, run it with the dependency present, then absent on a copy. Require normal output followed by a clear missing-library error and a usable shell. |
| 4.9 | `file and process checks passed` appears twice per configuration without `[portable] failure`. This covers the implemented Rust POSIX subset. |
| 4.10, 4.11 | L8 and L9 pass. Require exact pipeline counts and the saved line after reopening. |
| 4.12 | BLOCKED. A future guest toolchain must build a clean sample, run passing tests, propagate a deliberately failing test and rebuild changed inputs. Compiling on Linux cannot satisfy this check. |

### R6 · M5.1–5.8 • Network traffic succeeds, invalid peers fail and link recovery renews DHCP

**LAB.** The Galaxy Book5 has no supported native network transport in this
build. The ordinary prompt does not ship general `ping`, `ssh`, `git` or Wi-Fi
management commands. Use the test images and local peers below. Install OVMF,
Python cryptography and Paramiko, Git, mtools, dosfstools and the project build
dependencies. Keep host ports 24531 and 24532 free. Adjust the firmware path to
the installed OVMF code file. Run one script at a time.

```sh
SERIX_TEST_NET=1 make iso
python3 scripts/net-smoke.py
python3 scripts/net-smoke.py --ovmf /usr/share/OVMF/OVMF_CODE_4M.fd
python3 scripts/ip-smoke.py
python3 scripts/ip-smoke.py --ovmf /usr/share/OVMF/OVMF_CODE_4M.fd
```

| Goal | Required success evidence |
|---|---|
| 5.1 | BIOS and UEFI each pass five cases. One and four CPUs exchange 20 frames each. The mixed disk works, corrupt and silent responses are detected, and a no-NIC guest still reaches rsh. |
| 5.2 | The child without NETWORK is denied. The granted child succeeds. A closed socket ID is rejected after replacement. |
| 5.3 | The QEMU guest leases `10.0.2.15`, learns DNS `10.0.2.3`, sends `Serix UDP` and gets `UDP reply`. These addresses belong to this fixture only. |
| 5.4 | A lookup of `serix.test` succeeds, `silent.test` times out after bounded retries and the first lookup succeeds again. |
| 5.5 | A short transfer is detected. A fresh connection receives all 16384 bytes with exact contents. |
| 5.6 | A wrong-origin time reply is ignored. The accepted sample differs by less than one second and monotonic sleep advances. The local SNTP source is trusted for this test. |
| 5.7 | TLS accepts the trusted certificate for the right hostname. Wrong name, expiry and unknown trust root each fail. |
| 5.8 | The pinned Ed25519 host reaches SSH authentication. A changed key is rejected before authentication. The local server permits none authentication. |

Each IP run needs one PASS for one CPU and another for four CPUs. The carrier
test must also observe link loss, renewed DHCP, rejection of the old socket and
another UDP reply. It measures VirtIO Ethernet recovery only.

### R7 · M5.9–5.11 and M5.13–5.14 • Private checkouts survive a signed upgrade and fallback

**LAB.** These scripts generate disposable accounts, keys, certificates, disks
and boot media. No real account or network password is needed.

```sh
python3 scripts/accounts-smoke.py
python3 scripts/git-smoke.py
python3 scripts/update-smoke.py
python3 scripts/m5-smoke.py
make iso data
```

- **5.9–5.10** — Require the one-CPU and four-CPU login and credential checks
  from A2. Wrong keys fail. Test secrets are absent from raw disk and serial.
- **5.11** — The first clone per account fails with `Clone failed Transport`.
  Retry completes. Extracted working trees must have matching HEAD, a clean
  Git status, successful full fsck, exact binary and text files and no leftover
  `.clone-` directory. This is shallow dumb HTTPS with flat loose objects.
  The fixture is intentionally smaller than the Serix repository.
- **5.13** — A modified image and a wrong signing key each report
  `[update] rejected signature`. A stale version and wrong target report
  `rejected version` and `rejected target`. The boot area digest must stay unchanged.
- **5.14** — Require `[update] verified and installed version 2` and
  `[boot] image B` without the ISO. On a separate signed broken version 3
  fixture, manual fallback must reach `[boot] image A`. Both offline home checks
  must pass. The combined test uses one disk for tamper rejection, installation,
  both logins, clone retries, a reboot and recovery. It disables the trial
  sector only on that private disk. Never repeat that operation on hardware.

The installer accepts a blank VirtIO slot for a one-shot trial. Physical M2
installation, automatic fallback and repeated upgrades remain separate.
Recheck the normal ISO digest before using it on the laptop.

### R8 · M5.12 • Wi-Fi rejoins the test access point and transfers verified bytes without rebooting

**BLOCKED beyond B2.** Save the PCI and radio values now. Firmware load,
a native wireless driver, association and a supplicant remain prerequisites.
Once they exist, use an isolated access point you control with a disposable
credential. Keep unrelated devices off this test network.

1. Record driver and firmware revisions and the test AP band. Require successful
   association, a valid lease, gateway and DNS server. Do not publish credentials.
2. Resolve a known test hostname. Transfer a fixed file from a local peer and
   compare its digest with a separately recorded reference.
3. Disable only the test AP. Confirm link loss and bounded failure of an in-flight
   operation. Record detection time. Restore the AP without rebooting Serix.
4. Require reassociation, a usable lease, a new lookup and an identical file
   digest. Record recovery time and whether manual intervention was required.
   Repeat three times for confidence. A PCI ID, an AP scan or a cached address
   alone cannot satisfy this gate.
## Results sheet

Copy [the 55-row worksheet](HARDWARE_RESULTS.csv) for each build. Import **Goal**
as text to preserve the milestone and item numbers. Keep separate rows
or copies for different machines, builds and input paths. Each guide code
matches a heading above. Record the date, image digest and boot mode even for
failures. A blank result is not a pass.

### Run record

```text
Run ID / date / tester
Machine model / CPU / RAM / BIOS version
Serix commit / rsh revision / image type / SHA-256
UEFI / Secure Boot before, during, after / boot USB port
Attached storage models and sizes / disposable volume confirmed
Boot time to prompt / last visible checkpoint
Built-in keyboard / direct USB / port / hub / reconnect delay
Network PCI line
Intel BZ line or exact skip reason
Cold boot / shutdown / reboot / Windows restored
Serial available / log file / photo numbers
Test ID / command / expected / actual / status / repeat count
First failure / last working command / recovery action
```

### First-boot evidence to keep

| Evidence | What must be visible |
|---|---|
| 01 • B1 | Panel edges, shell prompt and a separate greeting line |
| 02 • B2 | Full PCI line, both register fields or exact skip reason |
| 03 • B3 | Device names and whether a data mount appeared |
| 04 • L1 | Keyboard path and typed output before and after reconnect |
| 05 • L4–L5 | Final diagnostic markers and the status immediately after each |
| 06 • W1 | Observed power transitions, return to prompt and firmware restoration |
| Optional • S5–S6 | Warm and cold readbacks, copy digest comparison and e2fsck status |

### If a check fails

| Symptom | First useful distinction | Next safe action |
|---|---|---|
| USB never appears | Firmware never selected the image | Verify P3, direct port and one-time UEFI menu. Preserve existing boot entries. |
| Limine appears but no shell | Loader succeeded at least partially | Photograph the last checkpoint and record elapsed time. Compare with the same ISO under OVMF. |
| Recovery kshell appears | Normal init did not finish | Type `logs` in kshell if responsive. Photograph the first failure. Do not run rsh tests there. |
| Text works but typing fails | Display and input have different outcomes | Try a direct wired keyboard, then a different port. Record which path worked. |
| Live root works but no NVMe | Boot payload can run from RAM | Compare P2 and B3. Leave storage mode unchanged. Skip SPARE. |
| A command is missing | Image, shell revision or prompt may differ | Check `help`, `ls /ubin`, ISO digest and whether you are at `rsh>`, `home>` or `edit>`. |
| Reboot loses a file | RAM scratch may have been used | Check S2 and the alias before any rewrite. Preserve the volume if both paths were correct. |
| Panic, repeated restarts or corruption | The last successful check bounds the failure | Stop the run, preserve logs and unmounted copies, and reproduce on a private fixture before retrying writes. |

Do not publish recovery keys, test keys, network credentials, private hostnames
or complete device serials. Share the shortest reproducible sequence and the
first wrong output. For the radio, B2 plus the model, firmware version and
image digest are sufficient for the next investigation.

### Evidence behind this guide

The reference ISO was exercised under QEMU UEFI with the default shell and
again with disposable data images. The rehearsal checked live device listing,
network inventory, self-tests, process and thread diagnostics, shell status,
timers, pipelines, write denial, writable self-test and reboot readback.
A fresh partition extraction, offline backup, restore and binary comparison
also passed. The wider historical qualification is recorded in the
[roadmap](ROADMAP.md) and [M5 test record](M5.md). No physical result is
pre-filled. This guide records what to look for when testing the Galaxy Book5.
