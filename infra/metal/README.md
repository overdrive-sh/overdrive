# Bare-metal KVM host

The shared native x86_64 KVM host (a DatabaseMart dedicated server; see
"The DatabaseMart host") on which
Overdrive's native-metal verification runs: the Cloud Hypervisor microVM
`kvm-tests`, the guest-kit lanes, and native-metal verification captures. The
Lima dev VM **cannot** gate that work: Cloud Hypervisor runs nested on Apple
Silicon there, so boots stall ~2/3 of the time and `--memory shared=on` never
boots at all. See `docs/feature/microvm-driver-cloud-hypervisor/spike/findings.md`.

Bare metal removes the nesting. That is the whole reason this exists.

Several worktrees use the box at once, each in its own checkout directory; day-to-day
use goes through `cargo xtask metal` (see "Durable runs and collection"), and
`bootstrap.sh` is invoked directly only to provision the box.

Which runs a virtualized host may serve is in `.claude/rules/testing.md` § "Running tests — native x86_64 bare-metal KVM host".

## Files

| File | Runs where | What |
|---|---|---|
| `databasemart-disks.sh` | The DatabaseMart box, as root, once | Clears the provider's disk mounts and builds the layout in "The DatabaseMart host". Dry run without arguments; `--apply` to change anything. |
| `cloud-init.yaml` | Scaleway, at install | The bare minimum to make the box **reachable**. Nothing else. Scaleway only. |
| `partitions.json` | Scaleway, at install | Optional custom disk layout (SATA/BIOS offer only) — no RAID, second disk left raw. Not used by the preferred flow. Scaleway only. |
| `bootstrap.sh` | Your laptop | rsync the tree up, then drive provisioning over ssh. |
| `provision.sh` | The box, as root | Media check, confinement identity, disks (the second disk's pool and data partitions), the volume pool — then calls `../provision/*.sh`. |
| `../provision/*.sh` | The box | Provisioning, including `install-quint.sh` (pinned Node + Quint + JDK + Apalache under `/opt/quint-toolchain`, wrapper at `/usr/local/bin/quint`). Written to be reusable by Lima, but **Lima does not invoke it today** — `infra/lima/overdrive-dev.yaml` still carries its own inline blocks, so the two drift. See the scope note in `common-system.sh` for the known divergences. |

## The DatabaseMart host

The current box is DatabaseMart's "Advanced Dedicated Server - NVMe"
(`baremetal-noxv`): 2 × Xeon E5-2697A v4 (64 threads, two NUMA nodes), 256 GB,
legacy BIOS boot, SATA in AHCI mode with no RAID controller. The login user is
`administrator`, with key-only SSH and passwordless sudo.

| Disk | Use |
|---|---|
| 120 GB SATA SSD | OS (`/`) |
| 4 TB NVMe + 2 TB NVMe | One LVM linear volume (group `ovdhome`), XFS, at `/home` |
| 2 TB NVMe | `provision.sh --second-disk`: 100 GB volume pool + XFS reflink at `/srv/vm` |
| 8 TB SATA HDD | `/srv/archive`, for cold storage only |

`/home` is on the big volume because `bootstrap.sh` puts every checkout, and so
every `target/` dir, under the login user's `$HOME`. On the 120 GB root disk
the first few workspaces would fill it. The volume spans two disks with no
redundancy; everything on it can be rebuilt (checkouts re-sync, target dirs
rebuild), so keep evidence you need with `cargo xtask metal pull`.

### Setting up a fresh delivery

1. **Disks.** DatabaseMart formats every non-root disk as whole-disk ext4 and
   mounts some of them at `/nvme0n1-disk`, `/nvme1n1-disk` and `/sda-disk`, under
   names that do not match the devices. `provision.sh` refuses a disk that
   carries a signature, so clear them first. `databasemart-disks.sh` does this
   and builds the layout above. Its disks are named by `/dev/disk/by-id`, so
   check them against `ls -l /dev/disk/by-id/` on a new machine, then:
   ```bash
   scp infra/metal/databasemart-disks.sh administrator@<ip>:
   ssh -t administrator@<ip> 'sudo bash databasemart-disks.sh'           # dry run
   ssh -t administrator@<ip> 'sudo bash databasemart-disks.sh --apply'
   ```
   It refuses to wipe a filesystem that holds anything besides `lost+found`.
   Log out of other SSH sessions first: a shell's writes under `/home` after
   the copy land on the old, hidden `/home`.
2. **GRUB.** The OS image was installed on a VM whose disk was `/dev/vda`, and
   GRUB's saved install device still says so. The first `grub-pc` upgrade then
   fails with "/dev/vda does not exist", and rebooting in that state leaves new
   GRUB modules beside old boot code. Point it at the SSD before upgrading:
   ```bash
   D=/dev/disk/by-id/ata-<the root SSD>
   echo "grub-pc grub-pc/install_devices multiselect $D" | sudo debconf-set-selections
   sudo dpkg --configure -a && sudo grub-install --target=i386-pc "$D"
   ```
3. **Upgrade and reboot.** `apt full-upgrade`, then reboot. Check that
   `findmnt /home` shows `/dev/mapper/ovdhome-home`: the line is `nofail`, so a
   failed mount leaves the old root-disk `/home` in place without an error.
   `/etc/update-manager/release-upgrades` is set to `Prompt=never` so the host
   stays on the release and kernel line Overdrive pins.
4. **Provision** from the laptop:
   ```bash
   infra/metal/bootstrap.sh administrator@<ip> \
     --second-disk /dev/disk/by-id/<the 2 TB pool NVMe> --pool-size 100G
   ```

`diskinfocheck.service` is DatabaseMart's inventory agent. It can fail at boot
with "Network is unreachable" because it starts before the network; it is not
ours, and nothing depends on it.

## Order of operations (Scaleway)

The steps below are for Scaleway Elastic Metal, the previous host. The
DatabaseMart box follows "Setting up a fresh delivery" above instead.

This is the flow for a fresh reinstall of the NVMe/UEFI offer (`nvme0n1` = OS,
`nvme1n1` = second disk). It needs no manual step on the box beyond the one
`bootstrap.sh` command.

1. **Reinstall with Scaleway's default layout.** Ubuntu. Paste `cloud-init.yaml`
   into the Cloud-init box. Keep the default partitioning (RAID1 over both
   disks). **Tick your SSH key** — Elastic Metal bakes in the keys present at
   install time; a key added afterwards does not appear.
2. **Wait for install**, then confirm by hand:
   ```bash
   ssh-keygen -R <ip>            # host key changes on reinstall
   ssh ubuntu@<ip> 'systemctl is-active ssh'
   ```
3. **Provision, with one command:**
   ```bash
   infra/metal/bootstrap.sh ubuntu@<ip> \
     --break-raid-disk /dev/disk/by-id/<second-disk> \
     --second-disk /dev/disk/by-id/<second-disk> --pool-size 15G
   ```
   NVMe names swap across boots, so name the second disk by its stable
   `/dev/disk/by-id/...` path (`ls -l /dev/disk/by-id/`; the whole-disk entry,
   not a `-part` one). `provision.sh` resolves it to the kernel name itself.
   `--break-raid-disk` reclaims the second mirror leg from the default RAID1
   (the arrays continue degraded on `nvme0n1`). `--second-disk` then partitions
   that disk: partition 1 is a 15 GiB pool partition, turned into the volume pool
   (see "The volume pool"); partition 2, named `overdrive-data`, is the rest of
   the disk, formatted XFS with `reflink=1` and mounted at `/srv/vm`, with an
   fstab line (`nofail`) naming the new filesystem's UUID — a line left by an
   earlier filesystem is replaced. Rerunning the same command changes nothing.
4. **Guest base image (done by step 3).** Every run needs
   `OVERDRIVE_METAL_KERNEL` and `OVERDRIVE_METAL_ROOTFS` (see `.env.example`:
   `/srv/vm/overdrive-testing/kernel` and `/srv/vm/overdrive-testing/rootfs.ext4`),
   and the `examples/*/prepare.sh` scripts and expectation runners read the same
   paths; a reinstall removes both with `/srv/vm`. Provisioning's user-mode step
   (`infra/provision/common-user.sh`) builds them with the one producer, the
   fixture's `stage_kernel` / `stage_rootfs`
   (`crates/overdrive-testing/src/vm_fixture.rs`), through the
   `overdrive-stage-guest-base-image` binary run as root. It first builds what the
   rootfs bakes in (BPF objects, `ovd_fwd.ko`, the static peer and
   `overdrive-init`) into its own cargo target dir, and installs the BPF toolchain
   with `cargo xtask dev-setup`. Rerunning leaves both files unchanged until the
   host kernel release or a baked-in program changes.
5. **Iterate** afterwards through `cargo xtask metal` (target from
   `OVERDRIVE_METAL_TARGET` in the environment or `.env`):
   ```bash
   cargo xtask metal sync
   ```
   `cargo xtask metal run` syncs as part of the run, so a separate `sync` is
   needed only to transfer source without running anything. Every sync also
   lands a standalone `.git` on the box (the repo's common dir plus this
   worktree's HEAD and index). The first sync moves the whole common dir; later
   syncs are incremental.

## Checkout-specific remote source

Each Git checkout owns one remote source and build directory. A linked
worktree's identity is its canonical worktree-specific Git directory, so a
branch switch or detached `HEAD` keeps the same remote directory. An ordinary
clone uses its physical checkout root and full branch ref; detached ordinary
clones are refused. The resulting full SHA-256 key selects
`~/overdrive-worktrees/<key>` or `~/overdrive-branches/<key>`. Branch spelling
is diagnostic only, so equal branches and names that sanitize alike cannot
merge source, build artifacts, or retained evidence.

Existing branch-name directories remain untouched. A new identity starts cold
and binds only a new or empty remote directory. The root file
`.overdrive-metal-checkout.v1` records the complete identity; an unbound
non-empty directory, malformed binding, or different owner is refused. An
`OVERDRIVE_METAL_REMOTE_SUBDIR` override selects a relative directory below the
physical remote home and receives the same full-owner check. The override is
refused if it contains an empty, `.` or `..` component, invalid characters, or
a symlink component.

Sync and pull share a lock derived from the canonical absolute remote
directory. Pull checks the binding but does not rebind it, so named evidence
can be retrieved after local source edits. `sync` and `pull` report a missing
remote `rsync` as `runner_preparation_failed` with status 75; they do not
install packages on the Metal box.

## Durable runs and collection

`cargo xtask metal run -- COMMAND [ARG ...]` registers a run record before
source transfer and native preflight, then starts the command under a root
transient systemd service. Ordinary runs take the shared physical-maintenance
barrier and the exclusive lock for their bound checkout. Independent worktrees
can run ordinary verification at the same time; sync, pull, and a run for the
same checkout still exclude one another. The service holds admission through
command completion and owned guest cleanup. It retains combined stdout/stderr,
the exact command result, and a completion receipt. The runner prints an
opaque 24-character run id:

```text
OVERDRIVE_METAL_RUN_ID=<run-id>
```

After `OVERDRIVE_METAL_RUN_STARTED` has been observed, losing the local SSH
route or the local `cargo xtask` process does not cancel the command. Collect
the retained log and exact command status later with:

```bash
cargo xtask metal collect <run-id>
```

Collection is read-only and can be repeated or run concurrently. It prints the
combined command log to stdout and emits a terminal marker on stderr. A command
status, including 255, is returned unchanged. Runner failures have stable
diagnostics for not-found, supervisor loss, malformed records, or a run that
never reached command start. Records live under
`/var/lib/overdrive-metal/runs/<run-id>/` on the box and are retained without
automatic pruning. A `checkout_timeout` diagnostic names the run holding the
checkout lease as `holder=<run-id>`, so `cargo xtask metal collect <run-id>`
retrieves it; the field is omitted when the holder's owner record is unreadable.

A long run holds its checkout lease and, for `--exclusive`, the maintenance
barrier, so another run, sync or pull of that checkout waits for it. Stop a run
that is no longer wanted by its id:

```bash
cargo xtask metal cancel <run-id>
```

`cancel` stops only that run's own transient unit and takes neither lock, so it
works while the run blocks everything else. The unit's `KillMode=mixed` signals
the supervisor, which forwards the stop to the command's process group; systemd
then kills what remains in the unit's control group (TLC/JVM, nextest, guests)
and runs the unit's finalizer, so the owned roots are removed and the checkout
lease and admission are released as for a run that ended on its own. A running
run prints `OVERDRIVE_METAL_RUN_CANCELLED run_id=<run-id>` and exits 0. A run
that has already finished prints `OVERDRIVE_METAL_RUN_FINISHED run_id=<run-id>`,
exits 0, and is left untouched. An unknown id is `run_not_found` (66) and a
malformed one `invalid_run_id` (64); a stop systemd refuses, with the unit still
live, is `cancel_failed` (74). A run stopped while queued behind a lease never
starts: `collect` reports `run_not_started` (75). A run stopped after its command
started is retained with the existing `supervisor_terminated` cause, so
`cargo xtask metal collect <run-id>` prints the output captured so far and
`OVERDRIVE_METAL_RUN_COMPLETE ... exit_code=143 cause=supervisor_terminated`
(143 is the command's own SIGTERM status; a command that traps the signal
reports whatever it exits with).

Ordinary commands use a closed existing-command grammar: Cargo
build/check/clippy/fmt, doctests, approved xtask build/setup/lint/model
commands, nextest, and the declared pure Sim programs. Other commands refuse before execution. `cargo nextest run`
always uses the checked-in placement wrapper: host-pure tests keep the original
exec chain, native-launcher tests get a private node view (network namespace
in vsock `local` mode, a per-run cgroup namespace and cgroup2 mount, its own
bpffs, and private `/run/overdrive` and `/run/netns`, so a `serve` boot reclaims
only that run's state), and
guest tests boot a fresh instance of their declared guest group from the test
binary's own host half. The wrapper preserves the selected binary, libtest
arguments, Nextest helper executables, test environment, retry number, and
actual attempt status. `guest-kit-prepare` prepares the guest kit; nothing
builds it on demand.

Use `--exclusive` for provisioning, physical-host maintenance, or another
existing command that needs arbitrary privileged authority. Never use it to run
tests: concurrent ordinary runs from different worktrees do not interfere. It takes exclusive
physical-maintenance ownership and waits for admitted ordinary runs to finish.
Native-metal verification captures (`verification/expectations/`) are not tests
and start from a runner script the ordinary grammar refuses, so they run
`--exclusive`, with their environment passed as `env KEY=VALUE` words (the local
environment does not reach the remote command).
For example, the host module-load step is an explicit administrative command:

```bash
cargo xtask metal run -- env OVERDRIVE_BPF_NATIVE=1 cargo xtask bpf-build
cargo xtask metal run -- cargo xtask guest-kit-prepare
cargo xtask metal run --exclusive -- cargo xtask kmod-load
cargo xtask metal run -- cargo nextest run -p overdrive-cli --features integration-tests,kvm-tests
```

The transient unit is intentionally not installed or reboot-persistent. A
reboot or an unrecordable supervisor/storage loss can leave a run without a
terminal record; collection reports supervisor loss and never invents a
command result. Generated files in the remote checkout still require an
explicit retrieval before a later one-way sync, which `cargo xtask metal pull`
performs.

### Placement, phases and configuration

A test declares the isolation `test-wrapper.sh` applies on the test itself, with
`#[overdrive_test(...)]` (`host_pure`, `native_launcher`, `guest = "<group>"`,
`lane_operator`, `lane_owner`), `placement!(host_pure)` per module or
`overdrive_test_default!(host_pure)` per host-only binary. The declaration is
written to the test binary as a placement record that the wrapper reads, and
`cargo xtask placement-lint` reports an unplaced test before any run; a test no
record places fails its Metal run as `test_unclassified`, status 78. See
`.claude/rules/testing.md` § "Test placement" for the forms, diagnostics and
authoring rules.

Each run record carries a phase: `waiting_for_lease` (queued for admission),
`preparing` (source transfer and native preflight), then `running`. Admission
waits up to `OVERDRIVE_METAL_LEASE_TIMEOUT_SECONDS` (default 120). Every run
also requires `OVERDRIVE_METAL_KERNEL` and `OVERDRIVE_METAL_ROOTFS` (readable
guest kernel and rootfs paths on the box); preflight fails closed with
`preflight_failed probe=guest_kernel` or `probe=guest_rootfs` without them.

## Pulling outputs back

```bash
cargo xtask metal pull specs/quint/<subsystem>/evidence
cargo xtask metal pull <path> [<path> ...]
```

Each named repo-relative path is rsynced from the box's tree bound to the
current Git checkout to the same path in the local checkout
(`bootstrap.sh --pull -- <path>...`). It takes that checkout's lock, so it
cannot race a sync or a run of that checkout, and it prints one
itemized line per transferred entry. It transfers only what is named, never
`target/` (except a path named beneath `target/quint/`), and never deletes
local files (no `--delete`), so files removed on the box stay locally until you
remove them. Absolute paths and paths with `..`, `.`, empty or `.git`
components are rejected, as is anything under `target/` other than beneath
`target/quint/`. `cargo xtask quint check` writes each check's logs and
counterexample traces there, so a failed check's traces come back with
`cargo xtask metal pull target/quint/<subsystem>/<run-id>`.
A run executes as root, so the box holds that output root-owned; pull reads that one prefix through `sudo` (unless `--no-sudo` is set).
A missing remote path or a nonzero rsync exit fails the command with that
status.

## Running the guest-kit `kvm-tests` lanes

The guest-kit lanes (the vsock walking skeleton, fault matrix and density
cells, the forwarder's VM-boundary cells, and the in-guest lane) do not build
anything inside a test. Run the setup commands above first against the same
checkout. The ordinary nextest command routes selected kernel tests through
their declared group, and retries start a fresh guest attempt. Do not run
`kmod-load` as part of an ordinary test command.

`guest-kit-prepare` builds `ovd_fwd.ko` for the running kernel, the static
scripted guest peer, the in-guest test binaries, and the shared-guest owner, and stages each at the path its existing fixture reads
(`xtask/src/guest_kit_prepare.rs`). A missing
artefact makes the fixture refuse with `LaneNotPrepared`, naming the path.
It also requires the running kernel's build tree and `sparse`, installed by
`infra/metal/provision.sh`; sparse is built from the pinned upstream commit
that passes the kernel's `checker-valid.sh`, and `musl-tools` builds the
static guest peer. The explicit exclusive `kmod-load` step loads this
workspace's module on the physical host for existing native prerequisites;
guest-group test bodies load their own module copy in their disposable
microVM.

`kmod-load` also keeps the `.ko` it loaded at
`/var/lib/overdrive-metal/modules/<uname -r>/ovd_fwd.ko`, and the
`overdrive-ovd-fwd.service` unit that `provision.sh` installs inserts that file
at boot. After a reboot the box therefore has the last module `kmod-load`
loaded, from whichever worktree ran it; a build from a different worktree still
needs its own `kmod-load`. A kernel with no recorded copy (after a kernel
upgrade) boots without the module until `kmod-build` and `kmod-load` run on it.

## Things that cost time on 2026-08-10 — read before debugging

**The login user is `ubuntu`, not `root`.** Root's `authorized_keys` carries the
stock forced-command banner telling you so.

**Ubuntu's image installs `openssh-server` but may leave `ssh.service`
disabled.** The box then boots, configures its network, answers ICMP, and sends
TCP RST on :22 because nothing is listening. `cloud-init.yaml` enables it, which
is why that file exists and why it must stay minimal — an SSH-driven script
cannot fix a box you cannot SSH into.

**Check media before believing anything else.** A box shipped with failing
disks and the symptom was not obvious: it booted, networked, and accepted
logins, but individual files returned `Input/output error` while their
neighbours in the same directory read fine, and binaries took `Bus error` as the
page cache drained. Hours went into the partition layout, the SSH key, and the
provider's console before anyone read a raw sector. `provision.sh` now does a
head+tail read of every disk and refuses to continue on failure.

The tell: **failures that are per-file and 100% reproducible, on the same
filesystem, are bad sectors.** A partitioning error cannot be file-selective —
it breaks the whole filesystem or none of it.

**On bad media, request a replacement — do not reinstall.** A reinstall lays
the OS back onto the same failing sectors, and a corrupted install write is the
likely explanation for the missing `ssh.service` symlink in the first place.

**Scaleway's rescue mode uses the user `rescue`** and netboots a RAM disk, so
nothing provisioned there survives. It is for diagnosis only. `bootstrap.sh`
against rescue mode does nothing useful.

**KVM-over-IP may be unusable on HP hardware.** If the console floods with
`DMAR: [INTR-REMAP] ... Blocked an interrupt request`, check the device id — on
the box we had, `01:00.0` was the iLO **itself**, so opening the console
generated the interrupts that produced the spam that made the console
unreadable. Use ssh.

## Custom partitioning is OPTIONAL — prefer the default

The only reason to touch partitioning is to obtain a **reflink-capable
filesystem** for P4 (`cp --reflink=auto`), since ext4 has no `FICLONE` and
Scaleway's installer accepts only `ext4`/`fat32`. The default layout mirrors
BOTH disks into RAID1, leaving no free device.

**Two ways to get there. Prefer the second.**

1. `partitions.json` — custom layout, no RAID, second disk left raw (`sdb1`),
   then `provision.sh --data-disk /dev/sdb1`. **Verified working on the
   EM-A116X-SSD (BIOS/SATA) only.** It leaves no pool partition.
2. **Default layout + `--break-raid-disk` + `--second-disk`** — take Scaleway's
   default untouched, then reclaim and partition the second mirror leg after
   install (step 3 above). It does not depend on the installer accepting a
   hand-written layout.

### Why (2) is safer — a trap worth knowing

Firmware mode differs per offer, and the partition layout MUST match:

| Offer | Firmware | First partition |
|---|---|---|
| EM-A116X-SSD (SATA) | **BIOS** | `"label": "legacy"`, no ESP |
| EM-I120E-NVMe (EPYC) | **UEFI** | `"label": "uefi"` + `fat32` at `/boot/efi` |

A layout copied from a BIOS machine onto a UEFI one **omits the ESP and will
not boot**. Always start from *that machine's own* default JSON (the console
shows it) and edit minimally — never reuse another offer's file.

### Device naming

SATA is `/dev/sda`, `/dev/sdb` with partitions `sda1`. NVMe is `/dev/nvme0n1`,
`/dev/nvme1n1` with partitions suffixed `p1`, `p2` — so `/dev/nvme1n1p1`, and
the whole disk is `/dev/nvme1n1`. NVMe names can swap across boots, so pass
`--second-disk` and `--break-raid-disk` the stable `/dev/disk/by-id/...` path
of the whole disk; after a reboot the disk carrying the pool is the one whose
partition is labelled `overdrive-volumes` (`lsblk -o NAME,PARTLABEL`).

## Why the data filesystem is formatted by provisioning

`[D5]` depends on the per-launch rootfs copy cost, and **ext4 has no `FICLONE`
support** — on ext4 the measurement silently degrades to a full copy and you
would wrongly conclude reflink does not help. Scaleway's installer only accepts
`ext4`/`fat32`, so `provision.sh` runs `mkfs.xfs -m reflink=1` itself on the
data partition, then proves it with a real `cp --reflink=always`.

## The volume pool (`--second-disk` + `--pool-size`)

`[vm.volume]` workloads carve their volumes from a pool the host must provide
(ADR-0313): one GPT partition whose name is `overdrive-volumes`, an LVM physical
volume on it, and the volume group `overdrive` with 4 MiB extents. Overdrive only
verifies it at boot. `--second-disk DISK --pool-size SIZE` makes `provision.sh`
create the partition (first, `SIZE` bytes, the Linux LVM type) and the data
partition (second, the rest of the disk), then turn the first into the pool:

```bash
cargo xtask metal run --exclusive -- infra/metal/provision.sh --build-user <login-user> \
  --second-disk /dev/disk/by-id/<second-disk> --pool-size 15G
```

Like `--data-disk`, the disk is always named, never detected. Partitioning
converges rather than applies once: a disk that already carries exactly this
layout is kept; a disk with no partitions, no signature and nothing mounted is
partitioned; any other disk (mounted, a RAID/LVM member, a filesystem, a different
layout) stops provisioning with `FATAL` and is left untouched. `--data-disk` and
`--volume-partition` still name existing partitions directly (for a disk
partitioned some other way) and cannot be combined with `--second-disk`.

The pool step converges the same way: a partition that already carries the label,
a physical volume, or a group is kept (a group is never recreated, because its
logical volumes are workload data), and only the missing steps run, so a rerun
after an interruption completes the pool and a rerun on a finished pool changes
nothing. An unlabelled partition is claimed only if it is unmounted, unheld and
carries no signature; it is zeroed first, then typed and labelled, so the label
means "wiped". A partition with any other signature, a group with another name,
or a group with another extent size stops provisioning with `FATAL` and nothing is
touched. The self-test at the end fails closed unless exactly one partition has
`PARTNAME=overdrive-volumes`, it is a physical volume in `overdrive` with 4 MiB
extents, it is the group's only member, and autoactivation of the group is off.
Without a named partition and without
an existing pool the step is skipped with a warning.

The group is created with autoactivation off (`vgchange --setautoactivation n`,
a flag in the group's metadata, shown by `vgs -o+autoactivation`), and a rerun
turns it off on an existing group without touching its logical volumes. The host's
LVM would otherwise activate every logical volume of the group at each boot; a
node-local volume must be inactive until a VM claims it, so after a reboot `lvs
overdrive` shows no `a` in the attribute column of any volume.

LVM runs with a private `LVM_SYSTEM_DIR` and a filter admitting only the pool
partition, as Overdrive runs it, so the host's `/etc/lvm` is neither read nor written.
