#!/usr/bin/env bash
# Bare-metal provisioning. Runs ON the box, as root, via infra/metal/bootstrap.sh.
#
# Everything shared with the Lima dev VM lives in infra/provision/ and is
# invoked from here. Only genuinely metal-specific work belongs in this file:
# real disks, real /dev/kvm permissions, and a real unprivileged VMM identity.
#
# Idempotent: safe to re-run against a live box.
#
# Usage:  sudo infra/metal/provision.sh [--break-raid-disk DISK]
#           [--second-disk DISK --pool-size SIZE]
#           [--data-disk PARTITION] [--volume-partition PARTITION]
#
# --second-disk DISK --pool-size SIZE   partition the whole second disk: a SIZE
#     (e.g. 15G) pool partition first, the rest as the XFS data partition. This
#     is the same as naming those two partitions with --volume-partition and
#     --data-disk, which stay available for a disk partitioned by other means.
set -euo pipefail

REPO="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
BUILD_USER="${BUILD_USER:-$(logname 2>/dev/null || echo root)}"
DATA_DISK=""          # empty = skip storage setup entirely (see below)
VM_DATA_DIR="/srv/vm"
PROBE_USER="ovdvmm"   # the unprivileged identity the VMM runs as

# The volume pool every VM volume is carved from (ADR-0313): a wiped GPT
# partition labelled POOL_LABEL, one LVM physical volume on it, and the volume
# group POOL_VG with 4 MiB extents. Overdrive only VERIFIES this at boot; this
# script is what creates it. The names and the extent size are the contract
# production reads, so they must match it exactly. The group is also created with
# autoactivation OFF: a node-local volume is active only while a VM holds it, so
# no logical volume may come up on its own at boot (the host's LVM autoactivation
# would otherwise activate every volume of the group on every boot).
VOLUME_PARTITION=""   # empty = create nothing; verify only if a pool already exists
POOL_LABEL="overdrive-volumes"
POOL_VG="overdrive"
POOL_EXTENT_BYTES=4194304
POOL_TYPE_GUID="E6D6D379-F507-44C2-A23C-238F2A3DF928"   # GPT "Linux LVM"

BREAK_RAID_DISK=""    # empty = never touch the RAID
SECOND_DISK=""        # empty = do not partition a disk; use --data-disk / --volume-partition as named
POOL_SIZE=""          # size of the pool partition on SECOND_DISK (numfmt IEC, e.g. 15G)
DATA_LABEL="overdrive-data"

while [ $# -gt 0 ]; do
  case "$1" in
    --data-disk) DATA_DISK="$2"; shift 2 ;;
    --build-user) BUILD_USER="$2"; shift 2 ;;
    --volume-partition) VOLUME_PARTITION="$2"; shift 2 ;;
    --break-raid-disk) BREAK_RAID_DISK="$2"; shift 2 ;;
    --second-disk) SECOND_DISK="$2"; shift 2 ;;
    --pool-size) POOL_SIZE="$2"; shift 2 ;;
    *) echo "unknown arg: $1" >&2; exit 1 ;;
  esac
done

log() { printf '\n########## [metal] %s\n' "$*"; }
[ "$(id -u)" -eq 0 ] || { echo "must run as root" >&2; exit 1; }

# ---------------------------------------------------------------------------
log "host facts — every probe verdict gets pinned to these"
# ---------------------------------------------------------------------------
# Scaleway substitutes hardware behind "or equivalent", so record what we
# ACTUALLY got. A verdict about older hardware is worthless without knowing
# which older hardware produced it.
uname -r
uname -m
grep -m1 '^model name' /proc/cpuinfo || true
grep -cE '^processor' /proc/cpuinfo | sed 's/^/logical cpus: /'
free -h | head -2
lsblk -dno NAME,SIZE,ROTA,MODEL || true

# Bare metal must be literal x86_64 with real virtualization extensions and NO nesting.
# x86 exposes vmx/svm in /proc/cpuinfo flags; aarch64 has no `flags` line at
# all, so this check must not run there or it fails on hardware that runs KVM
# fine. /dev/kvm presence is the portable signal.
[ "$(uname -m)" = "x86_64" ] || {
  echo "FATAL: native metal qualification requires literal x86_64" >&2
  exit 1
}
if ! grep -qE '^flags.*\b(vmx|svm)\b' /proc/cpuinfo; then
  echo "FATAL: no vmx/svm in /proc/cpuinfo — this host cannot run KVM" >&2
  exit 1
fi
[ -c /dev/kvm ] || {
  echo "FATAL: /dev/kvm missing — kvm module not loaded, or virtualization" >&2
  echo "       disabled in firmware. Cloud Hypervisor cannot run here." >&2
  exit 1
}
grep -qE '^flags.*\bvmx\b' /proc/cpuinfo && echo "virt: Intel VT-x"
grep -qE '^flags.*\bsvm\b' /proc/cpuinfo && echo "virt: AMD-V"
if command -v systemd-detect-virt >/dev/null 2>&1; then
  set +e
  V="$(systemd-detect-virt 2>/dev/null)"
  V_STATUS=$?
  set -e
  echo "systemd-detect-virt: ${V:-none}"
  # The whole reason this box exists is to escape nested virt. If we are
  # nested, say so loudly rather than reproducing the Lima flakiness silently.
  if [ "${V_STATUS}" -ne 1 ] || [ "${V}" != "none" ]; then
    echo "FATAL: host virtualization status is not native-none (${V:-unknown}, status=${V_STATUS})." >&2
    exit 1
  fi
else
  echo "FATAL: systemd-detect-virt is required for fail-closed native qualification" >&2
  exit 1
fi
! grep -qw hypervisor /proc/cpuinfo || {
  echo "FATAL: CPU hypervisor flag is present — native evidence is rejected" >&2
  exit 1
}

# ---------------------------------------------------------------------------
log "media sanity — fail fast on bad hardware"
# ---------------------------------------------------------------------------
# Added 2026-08-10 after a box shipped with failing media. The symptom was NOT
# obvious: the OS booted, networked, and accepted logins, but individual files
# returned EIO while their neighbours in the same directory read fine, and
# binaries took SIGBUS as the page cache drained. Hours went into chasing the
# partition layout, the SSH key, and Scaleway's console before anyone read a
# raw sector. Sixty seconds of surface read would have settled it immediately.
#
# This is not a full surface scan — it samples. A clean result does not prove
# healthy media; a dirty one proves the opposite and is worth aborting on.
# O_DIRECT is PREFERRED (it bypasses the page cache, so we read real media
# rather than something already cached) but it is NOT universally supported —
# on a WDC PC SA530 under kernel 7.0 it returns EINVAL for a read that succeeds
# perfectly well buffered. Treating that as bad media reports a HEALTHY machine
# as broken and tells the operator to return it. Verified 2026-08-10; the first
# version of this check did exactly that on a good box.
#
# So: probe whether O_DIRECT works at all, and fall back to buffered reads with
# the cache dropped first. Only a genuine read failure counts as bad media.
_read_probe() {  # <device> <count-MiB> [skip-MiB]
  local d="$1" cnt="$2" skip="${3:-0}" err
  if [ "${DIRECT_OK}" = "1" ]; then
    err="$(dd if="$d" of=/dev/null bs=1M count="$cnt" skip="$skip" \
              iflag=direct status=none 2>&1)" && return 0
  fi
  sync; echo 3 > /proc/sys/vm/drop_caches 2>/dev/null || true
  err="$(dd if="$d" of=/dev/null bs=1M count="$cnt" skip="$skip" status=none 2>&1)" && return 0
  LAST_ERR="$err"; return 1
}

FIRST_DISK="$(lsblk -dno NAME,TYPE | awk '$2=="disk"{print $1; exit}')"
DIRECT_OK=1
if ! dd if="/dev/${FIRST_DISK}" of=/dev/null bs=1M count=1 iflag=direct status=none 2>/dev/null; then
  DIRECT_OK=0
  echo "  note: O_DIRECT unsupported here — using buffered reads with cache drops"
fi

for dev in $(lsblk -dno NAME,TYPE | awk '$2=="disk"{print $1}'); do
  d="/dev/${dev}"
  printf '  %-14s ' "${d}"
  # Read the first and last 512 MiB. Bad blocks cluster at neither end
  # particularly, but a device that cannot serve its own extremes is done.
  SZ=$(blockdev --getsize64 "${d}" 2>/dev/null || echo 0)
  if [ "${SZ}" -eq 0 ]; then echo "unreadable size — SKIP"; continue; fi
  TAIL_SKIP=$(( SZ / 1048576 - 512 )); [ "${TAIL_SKIP}" -lt 0 ] && TAIL_SKIP=0
  if ! _read_probe "${d}" 512 0; then
    echo "READ ERROR at head — BAD MEDIA: ${LAST_ERR}"; MEDIA_BAD=1; continue
  fi
  if ! _read_probe "${d}" 512 "${TAIL_SKIP}"; then
    echo "READ ERROR at tail — BAD MEDIA: ${LAST_ERR}"; MEDIA_BAD=1; continue
  fi
  echo "head+tail readable"
done

# SMART, where the controller exposes it. Reallocated/pending sectors are the
# direct machine-readable version of what cost a day here.
if command -v smartctl >/dev/null 2>&1; then
  for dev in $(lsblk -dno NAME,TYPE | awk '$2=="disk"{print $1}'); do
    smartctl -H "/dev/${dev}" 2>/dev/null | grep -iE "SMART overall|result" || true
    smartctl -A "/dev/${dev}" 2>/dev/null \
      | grep -iE "Reallocated_Sector|Current_Pending|Offline_Uncorrectable|Media_Wearout" || true
  done
else
  echo "  (smartmontools not installed yet — installed below; re-run to get SMART)"
fi

# WRITE test. The read probes above are necessary but NOT sufficient — a disk
# whose head and tail read perfectly can still fail every write, which is
# exactly what happened on 2026-08-10: reads passed, then apt died with
# `I/O error, dev sda, sector … op 0x1:(WRITE)` -> aborted journal -> root
# remounted read-only. Provisioning is write-heavy, so a read-only health check
# gives false confidence precisely where it matters.
#
# Safe by construction: a normal file on the existing root fs (fsync'd, read
# back, removed). No raw writes to a mounted device.
printf '  %-14s ' "write+fsync /"
_WT="$(mktemp /var/tmp/.mediawrite.XXXXXX 2>/dev/null || echo '')"
if [ -z "${_WT}" ]; then
  echo "CANNOT CREATE TEMP FILE — filesystem already read-only?"; MEDIA_BAD=1
else
  if dd if=/dev/urandom of="${_WT}" bs=1M count=64 conv=fsync status=none 2>/dev/null \
     && [ "$(stat -c %s "${_WT}")" = "$((64*1024*1024))" ] \
     && dd if="${_WT}" of=/dev/null bs=1M status=none 2>/dev/null; then
    echo "ok"
  else
    echo "WRITE FAILED — BAD MEDIA (check dmesg for 'op 0x1:(WRITE)')"; MEDIA_BAD=1
  fi
  rm -f "${_WT}"
fi

# Raw write test on the data disk — safe because we are about to mkfs it.
if [ -n "${DATA_DISK}" ] && [ -b "${DATA_DISK}" ] \
   && ! findmnt -S "${DATA_DISK}" >/dev/null 2>&1; then
  printf '  %-14s ' "write ${DATA_DISK}"
  if dd if=/dev/zero of="${DATA_DISK}" bs=1M count=64 conv=fsync status=none 2>/dev/null; then
    echo "ok"
  else
    echo "WRITE FAILED — BAD MEDIA"; MEDIA_BAD=1
  fi
fi

# Anything the kernel already logged beats anything we can probe for.
if dmesg 2>/dev/null | grep -qiE "I/O error, dev |Detected aborted journal|Remounting filesystem read-only|critical medium error"; then
  echo "  !! kernel has ALREADY logged storage errors:"
  dmesg 2>/dev/null | grep -iE "I/O error, dev |aborted journal|Remounting filesystem read-only" | tail -5 | sed 's/^/     /'
  MEDIA_BAD=1
fi

if [ "${MEDIA_BAD:-0}" = "1" ]; then
  echo >&2
  echo "FATAL: a disk failed a basic read. Do NOT provision this machine." >&2
  echo "       Request a replacement rather than reinstalling — a reinstall" >&2
  echo "       simply writes the OS back onto failing media." >&2
  exit 1
fi

# ---------------------------------------------------------------------------
log "shared provisioning (infra/provision)"
# ---------------------------------------------------------------------------
"${REPO}/infra/provision/common-system.sh"

log "running-kernel module build prerequisites"
apt-get -o DPkg::Lock::Timeout=600 install -y --no-install-recommends \
	"linux-headers-$(uname -r)" musl-tools

# keyctl: the example runners start `serve` in a fresh session keyring
# (`setsid keyctl session - …`, examples/*/run-example.sh), which they require.
log "keyutils (keyctl for the example runners)"
apt-get -o DPkg::Lock::Timeout=600 install -y --no-install-recommends keyutils

# ---------------------------------------------------------------------------
log "Quint formal-methods toolchain (infra/provision/install-quint.sh)"
# ---------------------------------------------------------------------------
# Same prefix and bin dir as the Lima template (/opt/quint-toolchain,
# /usr/local/bin), so `cargo xtask quint …` finds `quint` on PATH under
# `cargo xtask metal run`'s `sudo env PATH=…`. The installer pins and
# checksum-verifies Node, Quint and the JDK, and skips what is already
# present, so re-running this script is cheap.
"${REPO}/infra/provision/install-quint.sh" /opt/quint-toolchain /usr/local/bin

# ---------------------------------------------------------------------------
log "vsock modules at every boot"
# ---------------------------------------------------------------------------
# `cargo xtask kmod-load` loads ovd_fwd with finit_module, which does not resolve
# module dependencies: ovd_fwd needs `vsock` resident first, and a fresh boot has
# none. vhost_vsock pulls in vsock and backs /dev/vhost-vsock for the VMM.
#
# vsock_loopback backs VMADDR_CID_LOCAL: serve's forwarder probe binds it, and
# without the module the bind fails with EADDRNOTAVAIL.
printf 'vhost_vsock\nvsock_loopback\n' > /etc/modules-load.d/overdrive-vsock.conf
modprobe vhost_vsock
modprobe vsock_loopback
lsmod | grep -E '^(vhost_vsock|vsock_loopback|vsock) '

# ---------------------------------------------------------------------------
log "ovd_fwd reloaded at every boot (overdrive-ovd-fwd.service)"
# ---------------------------------------------------------------------------
# `cargo xtask kmod-load` copies the module it loaded to
# MODULES_DIR/<uname -r>/ovd_fwd.ko whenever this directory exists. The unit
# inserts that copy after systemd-modules-load has put vsock in place, so a
# reboot brings back the last loaded build. A kernel with no recorded copy (a
# kernel upgrade) logs that and succeeds; kmod-build + kmod-load record one.
MODULES_DIR=/var/lib/overdrive-metal/modules
install -d -m 0755 "${MODULES_DIR}"
cat > /etc/systemd/system/overdrive-ovd-fwd.service <<UNIT
[Unit]
Description=Load the last recorded ovd_fwd module for this kernel
After=systemd-modules-load.service
Wants=systemd-modules-load.service

[Service]
Type=oneshot
RemainAfterExit=yes
ExecStart=/bin/sh -c 'ko="${MODULES_DIR}/\$\$(uname -r)/ovd_fwd.ko"; if [ -d /sys/module/ovd_fwd ]; then echo "ovd_fwd is already loaded"; elif [ -f "\$\$ko" ]; then exec /sbin/insmod "\$\$ko"; else echo "no ovd_fwd module recorded for kernel \$\$(uname -r); run kmod-build and kmod-load"; fi'

[Install]
WantedBy=multi-user.target
UNIT
systemctl daemon-reload
systemctl enable overdrive-ovd-fwd.service

# ---------------------------------------------------------------------------
log "io controller enabled at the cgroup root"
# ---------------------------------------------------------------------------
# serve enables +io under overdrive.slice, which the kernel refuses (ENOENT)
# unless the root cgroup already delegates io. systemd owns the root's
# subtree_control and enables io there when IO accounting is on by default, so
# set that rather than writing the root file, which systemd may undo.
install -d /etc/systemd/system.conf.d
printf '[Manager]\nDefaultIOAccounting=yes\n' > /etc/systemd/system.conf.d/overdrive-io.conf
systemctl daemon-reexec
grep -qw io /sys/fs/cgroup/cgroup.subtree_control \
  || { echo "FATAL: io is not enabled in /sys/fs/cgroup/cgroup.subtree_control" >&2; exit 1; }

# ---------------------------------------------------------------------------
log "/dev/kvm access — DELIBERATELY NOT the Lima 0666 rule"
# ---------------------------------------------------------------------------
# infra/lima/overdrive-dev.yaml installs a udev rule setting /dev/kvm to 0666
# so any user can open it. We do NOT replicate that here, on purpose.
#
# That rule is exactly what made P5's uid question ambiguous: an unprivileged
# VMM could open /dev/kvm only because the mode was world-writable, which tells
# you nothing about a production host. P5 then proved the realistic shape works
# — an unprivileged uid in the `kvm` group against /dev/kvm at 0660 root:kvm.
# This box keeps the distro default so that result stays honest.
ls -l /dev/kvm
if [ "$(stat -c '%a' /dev/kvm)" = "666" ]; then
  echo "WARNING: /dev/kvm is 0666 on this host; P5's uid evidence will be vacuous." >&2
fi

log "unprivileged VMM identity: ${PROBE_USER}"
getent group kvm >/dev/null || groupadd --system kvm
if ! id -u "${PROBE_USER}" >/dev/null 2>&1; then
  useradd --system --no-create-home --shell /usr/sbin/nologin -G kvm "${PROBE_USER}"
else
  usermod -aG kvm "${PROBE_USER}"
fi
id "${PROBE_USER}"

# The BUILD USER needs /dev/kvm too — it is the account that actually runs the
# probes (bootstrap.sh's --sync-only loop, then `cargo xtask`/run.sh by hand).
# Ubuntu's default cloud user is NOT in the kvm group, and we deliberately keep
# /dev/kvm at 0660 root:kvm rather than the Lima 0666 rule, so without this the
# FIRST cloud-hypervisor launch fails EACCES — looking like a CH bug, which is
# precisely the misattribution this box exists to eliminate.
if [ "${BUILD_USER}" != "root" ] && id -u "${BUILD_USER}" >/dev/null 2>&1; then
  usermod -aG kvm "${BUILD_USER}"
  echo "  ${BUILD_USER} added to kvm: $(id -nG "${BUILD_USER}")"
  echo "  NOTE: group membership needs a NEW login — the current ssh session"
  echo "        does not have it. Reconnect before running probes."
fi

# Prove it by ACTUALLY OPENING the device — this is the P5 precondition.
#
# Do NOT use `test -r` / `test -w`. Those call access(2), which disagrees with
# reality here: on this box `test -r /dev/kvm` as ovdvmm returns FALSE while
# `open(/dev/kvm, O_RDWR)` from the same user SUCCEEDS. access(2) is an
# advisory pre-check and is exactly the call the TOCTOU guidance says never to
# gate an open on. The first version of this check used it and FATAL'd on a
# correctly-configured machine. Verified 2026-08-10.
if runuser -u "${PROBE_USER}" -- sh -c 'exec 3<>/dev/kvm' 2>/dev/null; then
  echo "+++ ${PROBE_USER} opened /dev/kvm O_RDWR (group membership, no 0666 needed)"
else
  echo "FATAL: ${PROBE_USER} cannot open /dev/kvm — P5 confinement cannot run" >&2
  echo "       groups: $(id -nG "${PROBE_USER}")   perms: $(stat -c '%A %U:%G' /dev/kvm)" >&2
  exit 1
fi

# ---------------------------------------------------------------------------
# Optional: reclaim a disk from Scaleway's default RAID1.
#
# Scaleway's default Elastic Metal layout mirrors BOTH disks (md0=/boot,
# md1=/) and its installer only accepts ext4/fat32 — it rejects `"format":
# "xfs"` outright. That leaves no free device for the reflink-capable data
# volume P4 needs.
#
# Preferred fix is the custom partition JSON (raids: [], sdb1 left
# unformatted). Where that is rejected, this reclaims the second mirror leg
# after the fact: fail+remove its partitions from every md array, then hand
# the whole disk to --data-disk. The arrays continue degraded on the surviving
# disk, which is the correct trade for a throwaway probe box.
#
# Destructive and irreversible, so it is opt-in and heavily guarded.
# ---------------------------------------------------------------------------
if [ -n "${BREAK_RAID_DISK}" ]; then
  log "reclaiming ${BREAK_RAID_DISK} from RAID"
  [ -b "${BREAK_RAID_DISK}" ] || { echo "FATAL: ${BREAK_RAID_DISK} is not a block device" >&2; exit 1; }
  # NVMe names swap across boots; the operator passes a stable /dev/disk/by-id
  # path, and the comparisons below are against kernel names.
  BREAK_RAID_DISK="$(readlink -f "${BREAK_RAID_DISK}")"

  # Guard: never touch the disk the live root is actually served from.
  #
  # Resolve parent disks with `lsblk -ndo PKNAME`. TWO traps here, both hit:
  #   1. Do NOT sed trailing digits — /dev/nvme0n1p2 becomes /dev/nvme0n1p,
  #      which matches no device, so the guard passes when it must refuse.
  #   2. `--nodeps` (-d) is MANDATORY. Without it lsblk prints the whole
  #      subtree, and a RAID-member partition HAS a child (the md device),
  #      so the output is two lines and `head -1` returns md's parent (the
  #      partition) rather than the partition's parent (the disk). Verified
  #      2026-08-10: the guard reported root as living on /dev/nvme0n1p4.
  # The sed approach is silently WRONG on NVMe: /dev/nvme0n1p2 -> /dev/nvme0n1p,
  # which matches no real device, so the "would this orphan root?" check below
  # passes when it must refuse. What then saved the root disk was util-linux
  # refusing O_EXCL on a claimed device — luck, not a guard.
  ROOT_SRC="$(findmnt -no SOURCE / || true)"
  ROOT_DISKS=""
  if [[ "${ROOT_SRC}" == /dev/md* ]]; then
    for m in $(mdadm --detail "${ROOT_SRC}" 2>/dev/null \
               | awk '/\/dev\/(sd|nvme|vd)/ {print $NF}'); do
      ROOT_DISKS="${ROOT_DISKS}/dev/$(lsblk -ndo PKNAME "${m}" 2>/dev/null)"$'\n'
    done
  else
    ROOT_DISKS="/dev/$(lsblk -ndo PKNAME "${ROOT_SRC}" 2>/dev/null)"
  fi
  ROOT_DISKS="$(echo "${ROOT_DISKS}" | grep -v '^/dev/$' | sort -u)"
  echo "root is on ${ROOT_SRC} (disks: ${ROOT_DISKS//$'\n'/ })"

  # Refuse if removing this disk would leave root with no backing device.
  REMAINING="$(echo "${ROOT_DISKS}" | grep -v "^${BREAK_RAID_DISK}$" || true)"
  if [ -z "${REMAINING}" ]; then
    echo "FATAL: ${BREAK_RAID_DISK} is the ONLY disk backing root — refusing" >&2
    exit 1
  fi

  # Release ANY active swap on the target disk first. Scaleway's default layout
  # puts a swap partition on the second disk; it is not an md member, so the
  # fail/remove loop skips it, and the device stays claimed. wipefs then fails
  # EBUSY — silently, under `|| true` — and the script cheerfully reports the
  # disk as free when it is not.
  for sw in $(awk 'NR>1{print $1}' /proc/swaps 2>/dev/null); do
    case "${sw}" in
      "${BREAK_RAID_DISK}"*) echo "  swapoff ${sw}"; swapoff "${sw}" || true
                             SW_UUID="$(blkid -s UUID -o value "${sw}" 2>/dev/null || true)"
                             [ -n "${SW_UUID}" ] && sed -i "\|UUID=${SW_UUID}|d" /etc/fstab ;;
    esac
  done

  for md in /dev/md*; do
    [ -b "${md}" ] || continue
    for part in $(mdadm --detail "${md}" 2>/dev/null \
                  | awk '/\/dev\/(sd|nvme|vd)/ {print $NF}'); do
      # Match by PARENT DISK, not a digit-suffix regex — `nvme0n1p2` is not
      # `<disk><digits>`, so the old pattern never matched NVMe at all.
      [ "/dev/$(lsblk -ndo PKNAME "${part}" 2>/dev/null)" = "${BREAK_RAID_DISK}" ] || continue
      echo "  ${md}: fail+remove ${part}"
      mdadm "${md}" --fail "${part}"   || true
      mdadm "${md}" --remove "${part}" || true
    done
  done

  # Drop the now-stale array members so mdadm does not re-add on reboot.
  mdadm --zero-superblock "${BREAK_RAID_DISK}"* 2>/dev/null || true
  wipefs -a "${BREAK_RAID_DISK}" 2>/dev/null || true

  # VERIFY the wipe rather than announcing it. The previous version printed
  # "is now free" unconditionally, which was a lie whenever the device was
  # still claimed — and the next step then walked into a corrupt fstab.
  if blkid -p "${BREAK_RAID_DISK}" >/dev/null 2>&1 || \
     lsblk -no TYPE "${BREAK_RAID_DISK}" | grep -q '^part$'; then
    echo "FATAL: ${BREAK_RAID_DISK} is still claimed after the reclaim attempt:" >&2
    lsblk "${BREAK_RAID_DISK}" >&2; blkid "${BREAK_RAID_DISK}"* 2>/dev/null >&2 || true
    echo "       Refusing to report it free. Investigate before using --data-disk." >&2
    exit 1
  fi

  echo "--- array state after reclaim:"
  cat /proc/mdstat || true
  echo "--- ${BREAK_RAID_DISK} verified free; pass it as --data-disk"
fi

# ---------------------------------------------------------------------------
# Optional: partition the whole second disk (--second-disk / --pool-size).
# ---------------------------------------------------------------------------
# Layout, in order: partition 1 = the volume pool (fixed size, named by
# _pool_converge, which zeroes and labels it), partition 2 = the XFS data
# filesystem (rest of the disk, named ${DATA_LABEL}). Observe -> diff ->
# converge: a disk that already carries exactly this layout is kept as is; a
# blank, unmounted, signature-free disk with no partitions is partitioned; any
# other disk (mounted, a RAID or root member, a filesystem, a different
# layout) is refused and left untouched. The disk is NEVER auto-detected.
_disk_fatal() { echo "FATAL: second disk: $*" >&2; exit 1; }

_disk_part_numbers() {
  local d p
  d="$(basename "$1")"
  for p in /sys/class/block/"${d}"/"${d}"*/partition; do
    [ -r "${p}" ] && cat "${p}"
  done | sort -n
}

_disk_part_dev() {
  case "$1" in
    *[0-9]) printf '%sp%s' "$1" "$2" ;;
    *)      printf '%s%s' "$1" "$2" ;;
  esac
}

_disk_part_name() {
  sgdisk -i "$2" "$1" | sed -n "s/^Partition name: '\(.*\)'\$/\1/p"
}

if [ -n "${SECOND_DISK}" ] || [ -n "${POOL_SIZE}" ]; then
  log "second disk ${SECOND_DISK:-?}: ${POOL_SIZE:-?} volume pool + XFS data"
  [ -n "${SECOND_DISK}" ] && [ -n "${POOL_SIZE}" ] \
    || _disk_fatal "--second-disk and --pool-size go together"
  [ -z "${DATA_DISK}" ] && [ -z "${VOLUME_PARTITION}" ] \
    || _disk_fatal "--second-disk names both partitions itself; do not combine it with --data-disk or --volume-partition"
  [ -b "${SECOND_DISK}" ] || _disk_fatal "${SECOND_DISK} is not a block device"
  SECOND_DISK="$(readlink -f "${SECOND_DISK}")"
  [ "$(lsblk -dno TYPE "${SECOND_DISK}")" = "disk" ] \
    || _disk_fatal "${SECOND_DISK} is not a whole disk — pass the disk, not a partition"
  command -v sgdisk >/dev/null 2>&1 || \
    apt-get -o DPkg::Lock::Timeout=600 install -y --no-install-recommends gdisk
  for _tool in sgdisk numfmt blockdev partx wipefs lsblk blkid findmnt; do
    command -v "${_tool}" >/dev/null 2>&1 || _disk_fatal "${_tool} is required"
  done
  POOL_BYTES="$(numfmt --from=iec "${POOL_SIZE}")" \
    || _disk_fatal "--pool-size ${POOL_SIZE} is not a size (e.g. 15G)"
  [ "${POOL_BYTES}" -ge 1073741824 ] && [ $((POOL_BYTES % 1048576)) -eq 0 ] \
    || _disk_fatal "--pool-size must be a whole number of MiB and at least 1G"
  POOL_MIB=$((POOL_BYTES / 1048576))

  mapfile -t _parts < <(_disk_part_numbers "${SECOND_DISK}")
  _layout_ok=0
  if [ "${#_parts[@]}" -eq 2 ] && [ "${_parts[0]}" = "1" ] && [ "${_parts[1]}" = "2" ]; then
    _p1="$(_disk_part_dev "${SECOND_DISK}" 1)"; _p2="$(_disk_part_dev "${SECOND_DISK}" 2)"
    _n1="$(_disk_part_name "${SECOND_DISK}" 1)"; _n2="$(_disk_part_name "${SECOND_DISK}" 2)"
    _s1="$(blockdev --getsize64 "${_p1}")"
    _diff=$(( _s1 > POOL_BYTES ? _s1 - POOL_BYTES : POOL_BYTES - _s1 ))
    if { [ "${_n1}" = "" ] || [ "${_n1}" = "${POOL_LABEL}" ]; } \
       && [ "${_n2}" = "${DATA_LABEL}" ] && [ "${_diff}" -lt 1048576 ]; then
      _layout_ok=1
    else
      _disk_fatal "${SECOND_DISK} has two partitions but not this layout (names '${_n1}'/'${_n2}', first is ${_s1} bytes; want ''|${POOL_LABEL} of ${POOL_BYTES} bytes, then ${DATA_LABEL}) — refusing to repartition it"
    fi
  fi

  if [ "${_layout_ok}" -eq 1 ]; then
    echo "${SECOND_DISK} already carries the pool + data layout — kept"
  else
    [ "${#_parts[@]}" -eq 0 ] \
      || _disk_fatal "${SECOND_DISK} already has partitions (${_parts[*]}) that are not this layout — refusing to repartition it"
    lsblk -nlo MOUNTPOINTS "${SECOND_DISK}" | grep -q . \
      && _disk_fatal "${SECOND_DISK} is mounted — refusing to partition it"
    lsblk -nlo TYPE "${SECOND_DISK}" | grep -qE '^(raid|md|lvm|crypt)' \
      && _disk_fatal "${SECOND_DISK} backs a RAID/LVM/crypt device — refusing to partition it; use --break-raid-disk first"
    grep -qw "$(basename "${SECOND_DISK}")" /proc/mdstat 2>/dev/null \
      && _disk_fatal "${SECOND_DISK} is an active md member — refusing to partition it; use --break-raid-disk first"
    if blkid -p "${SECOND_DISK}" >/dev/null 2>&1; then
      _disk_fatal "${SECOND_DISK} carries a signature ($(blkid -p "${SECOND_DISK}")) — refusing to wipe it; clear it by hand if intended"
    fi
    echo "partitioning ${SECOND_DISK}: ${POOL_MIB} MiB pool, then ${DATA_LABEL} for the rest"
    sgdisk --clear "${SECOND_DISK}"
    sgdisk -n "1:0:+${POOL_MIB}M" -t "1:${POOL_TYPE_GUID}" "${SECOND_DISK}"
    sgdisk -n "2:0:0" -t "2:8300" -c "2:${DATA_LABEL}" "${SECOND_DISK}"
    partx --update "${SECOND_DISK}" 2>/dev/null || partx --add "${SECOND_DISK}"
    udevadm settle 2>/dev/null || true
    _p1="$(_disk_part_dev "${SECOND_DISK}" 1)"; _p2="$(_disk_part_dev "${SECOND_DISK}" 2)"
    for _i in $(seq 1 20); do
      [ -b "${_p1}" ] && [ -b "${_p2}" ] && break
      sleep 0.5
    done
    [ -b "${_p1}" ] && [ -b "${_p2}" ] || _disk_fatal "the kernel did not create ${_p1} and ${_p2}"
    # The new partitions overlay arbitrary old bytes; drop any stale signature so
    # the pool claim and mkfs see blank devices. The pool partition is zeroed
    # and labelled by the pool step below.
    wipefs -a "${_p1}" "${_p2}" >/dev/null
  fi
  VOLUME_PARTITION="${_p1}"
  DATA_DISK="${_p2}"
  echo "pool partition ${VOLUME_PARTITION}, data partition ${DATA_DISK}"
fi

# The pool runs BEFORE the data filesystem is mounted. The kernel exports a
# partition's PARTNAME only from a whole-table re-read (BLKRRPART); the
# per-partition BLKPG add/resize carries no name (block/ioctl.c:56-63 @ v7.0),
# and a whole-table re-read is refused while any partition of the disk is in
# use. With --second-disk both partitions live on one disk, so the label must
# land while /srv/vm is still unmounted.
# ---------------------------------------------------------------------------
log "volume pool (partition ${POOL_LABEL}, physical volume, volume group ${POOL_VG})"
# ---------------------------------------------------------------------------
# Observe -> diff -> converge (.claude/rules/reconcilers.md, Bar 1), never
# apply-once: every sub-step looks at what exists and does only what is missing,
# so an interrupted run is completed by the next one and a finished pool is
# left untouched. Nothing here wipes, relabels or recreates a partition, a
# physical volume or a volume group that already has the right shape — the
# volumes carved from the group live there.
#
# Like --data-disk, the device is NEVER auto-detected: partitioning is
# destructive, so --volume-partition names one existing, unused partition
# (partitions.json reserves /dev/sdb2 for it at install). Without the flag and
# without an existing pool the step is skipped, loudly.
#
# LVM runs the way Overdrive runs it: one-shot, with a private LVM_SYSTEM_DIR
# and a filter that admits only the pool partition. The host's /etc/lvm
# (including its devices file) is neither read nor written, so the host's own
# LVM tools never register the pool, and no other device can be touched.
_pool_fatal() { echo "FATAL: volume pool: $*" >&2; exit 1; }

# Partitions whose kernel PARTNAME is exactly the pool label — the same sysfs
# attribute production discovers the pool by (feature-delta, Port).
_pool_partitions() {
  local uevent
  for uevent in /sys/class/block/*/uevent; do
    [ -r "${uevent}" ] || continue
    grep -qxF "PARTNAME=${POOL_LABEL}" "${uevent}" || continue
    basename "$(dirname "${uevent}")"
  done
}

# Prints the filesystem/LVM signature type of a device, empty when it is blank.
# blkid -p exits 2 for "nothing found"; any other failure is not "blank".
_pool_signature() {
  local type
  if type="$(blkid -p -s TYPE -o value "$1" 2>/dev/null)"; then
    printf '%s' "${type}"
  else
    [ "$?" -eq 2 ] || _pool_fatal "cannot probe $1 for signatures"
  fi
}

# lvm, admitting only ${POOL_DEVICE}. udev is off: this host's udev must not
# race a one-shot metadata write, and the node Overdrive targets has none.
_pool_lvm() {
  LVM_SYSTEM_DIR="${POOL_LVM_DIR}" lvm "$@" --config \
    "devices { filter = [ \"a|^${POOL_DEVICE}\$|\", \"r|.*|\" ] use_devicesfile = 0 } activation { udev_sync = 0 udev_rules = 0 monitoring = 0 }"
}

_pool_trim() { tr -d '[:space:]'; }

# "enabled" while the group's logical volumes are activated at boot; empty once
# autoactivation is off.
_pool_autoactivation() {
  _pool_lvm vgs --noheadings -o autoactivation "${POOL_VG}" | _pool_trim
}

# OBSERVE + CONVERGE the partition and the LVM objects on ${POOL_DEVICE}.
_pool_converge() {
  local name parent number current sig vg other
  local -a claimed
  name="$(basename "${POOL_DEVICE}")"
  [ "$(lsblk -dno TYPE "${POOL_DEVICE}")" = "part" ] \
    || _pool_fatal "${POOL_DEVICE} is not a partition — pass the PARTITION, e.g. /dev/sdb2"
  parent="/dev/$(lsblk -ndo PKNAME "${POOL_DEVICE}")"
  number="$(cat "/sys/class/block/${name}/partition")"
  [ "$(lsblk -dno PTTYPE "${parent}")" = "gpt" ] \
    || _pool_fatal "${parent} does not carry a GPT table — the pool partition is found by its GPT name"

  # Exactly one pool partition may exist on the host. Another one carrying the
  # label would make production's discovery ambiguous.
  mapfile -t claimed < <(_pool_partitions)
  for other in "${claimed[@]}"; do
    [ "${other}" = "${name}" ] || _pool_fatal "another partition already carries the label ${POOL_LABEL}: /dev/${other}"
  done

  current="$(sed -n 's/^PARTNAME=//p' "/sys/class/block/${name}/uevent")"
  if [ "${current}" = "${POOL_LABEL}" ]; then
    echo "  ${POOL_DEVICE} already carries the label ${POOL_LABEL} — partition converged"
  else
    # CLAIM a partition that is not yet the pool's. It must be provably unused:
    # a partition that is mounted, held, or carries any signature is somebody's
    # data, and is refused rather than wiped.
    findmnt -S "${POOL_DEVICE}" >/dev/null 2>&1 \
      && _pool_fatal "${POOL_DEVICE} is mounted — refusing to claim it"
    [ -z "$(ls -A "/sys/class/block/${name}/holders")" ] \
      || _pool_fatal "${POOL_DEVICE} is held by another device — refusing to claim it"
    [ -z "$(_pool_signature "${POOL_DEVICE}")" ] \
      || _pool_fatal "${POOL_DEVICE} carries a signature ($(blkid -p "${POOL_DEVICE}")) — refusing to wipe it; clear it by hand if intended"

    # Wipe BEFORE labelling. LVM zeroes at most the first 4 KiB of a new volume,
    # so a volume's contents are those of its extents and the partition must be
    # zero (ADR-0313). The label is the "wiped" mark: a crash before it re-wipes
    # on the next run, a crash after it never wipes again.
    echo "  zeroing ${POOL_DEVICE} (kernel zeroout; takes as long as the disk needs)"
    blkdiscard --zeroout "${POOL_DEVICE}"
    sfdisk --part-type "${parent}" "${number}" "${POOL_TYPE_GUID}"
    sfdisk --part-label "${parent}" "${number}" "${POOL_LABEL}"
    # The kernel exports PARTNAME from the table it last read, and only a
    # whole-table re-read refreshes it (BLKPG carries no name). The re-read is
    # refused while another partition of the disk is in use; then the label is
    # on disk and takes effect at the next boot, and this run stops.
    blockdev --rereadpt "${parent}" \
      || _pool_fatal "${POOL_DEVICE} is labelled on disk, but ${parent} is in use so the kernel cannot re-read its table — reboot and rerun"
    udevadm settle 2>/dev/null || true
    current="$(sed -n 's/^PARTNAME=//p' "/sys/class/block/${name}/uevent")"
    [ "${current}" = "${POOL_LABEL}" ] \
      || _pool_fatal "the kernel does not export PARTNAME=${POOL_LABEL} for ${POOL_DEVICE} after labelling it"
    echo "  ${POOL_DEVICE} labelled ${POOL_LABEL}"
  fi

  sig="$(_pool_signature "${POOL_DEVICE}")"
  case "${sig}" in
    "")
      echo "  creating the physical volume on ${POOL_DEVICE}"
      _pool_lvm pvcreate --yes "${POOL_DEVICE}"
      vg=""
      ;;
    LVM2_member)
      echo "  ${POOL_DEVICE} is already a physical volume — kept"
      vg="$(_pool_lvm pvs --noheadings -o vg_name "${POOL_DEVICE}" | _pool_trim)"
      ;;
    *)
      _pool_fatal "${POOL_DEVICE} carries a ${sig} signature, not an LVM physical volume — refusing to wipe it"
      ;;
  esac

  if [ -z "${vg}" ]; then
    # No group yet: a fresh PV, or a run interrupted between pvcreate and vgcreate.
    echo "  creating the volume group ${POOL_VG} (${POOL_EXTENT_BYTES}-byte extents)"
    _pool_lvm vgcreate --physicalextentsize "${POOL_EXTENT_BYTES}b" --setautoactivation n \
      "${POOL_VG}" "${POOL_DEVICE}"
  elif [ "${vg}" = "${POOL_VG}" ]; then
    # An existing group is never recreated: its logical volumes are workload
    # data. A wrong extent size is reported by the self-test below, not "fixed".
    echo "  volume group ${POOL_VG} already exists — kept"
    # Autoactivation is a metadata flag, so a group made without it converges in
    # place (no logical volume is touched or deactivated by it).
    if [ "$(_pool_autoactivation)" = "enabled" ]; then
      echo "  turning off autoactivation of ${POOL_VG}"
      _pool_lvm vgchange --setautoactivation n "${POOL_VG}"
    fi
  else
    _pool_fatal "${POOL_DEVICE} belongs to the volume group '${vg}', not ${POOL_VG} — refusing to touch it"
  fi
}

# SELF-TEST. Fails closed: anything it cannot positively confirm is fatal.
# Checks what production relies on — one partition by PARTNAME, a physical
# volume on it, and the group with the right extent size and no other member.
_pool_verify() {
  local -a claimed
  local name uevent extent pv_lines
  mapfile -t claimed < <(_pool_partitions)
  [ "${#claimed[@]}" -eq 1 ] \
    || _pool_fatal "self-test: expected exactly one partition with PARTNAME=${POOL_LABEL}, found ${#claimed[@]}"
  name="${claimed[0]}"
  [ "/dev/${name}" = "${POOL_DEVICE}" ] \
    || _pool_fatal "self-test: PARTNAME=${POOL_LABEL} is /dev/${name}, expected ${POOL_DEVICE}"
  uevent="/sys/class/block/${name}/uevent"
  grep -qxF "DEVTYPE=partition" "${uevent}" \
    || _pool_fatal "self-test: ${POOL_DEVICE} is not a partition"
  [ "$(lsblk -dno PTTYPE "/dev/$(lsblk -ndo PKNAME "${POOL_DEVICE}")")" = "gpt" ] \
    || _pool_fatal "self-test: the table holding ${POOL_DEVICE} is not GPT"

  [ "$(_pool_signature "${POOL_DEVICE}")" = "LVM2_member" ] \
    || _pool_fatal "self-test: ${POOL_DEVICE} is not an LVM physical volume"
  [ "$(_pool_lvm pvs --noheadings -o vg_name "${POOL_DEVICE}" | _pool_trim)" = "${POOL_VG}" ] \
    || _pool_fatal "self-test: the physical volume ${POOL_DEVICE} is not in the volume group ${POOL_VG}"

  extent="$(_pool_lvm vgs --noheadings --nosuffix --units b -o vg_extent_size "${POOL_VG}" | _pool_trim)"
  extent="${extent%%.*}"
  [ "${extent}" = "${POOL_EXTENT_BYTES}" ] \
    || _pool_fatal "self-test: ${POOL_VG} has ${extent:-unknown}-byte extents, expected ${POOL_EXTENT_BYTES}; refusing to recreate a group that may hold volumes"

  [ -z "$(_pool_autoactivation)" ] \
    || _pool_fatal "self-test: ${POOL_VG} has autoactivation enabled, so its volumes would be active after a reboot"

  # Unfiltered: no other device may belong to a group of the same name, and the
  # pool partition must be the group's only member.
  pv_lines="$(LVM_SYSTEM_DIR="${POOL_LVM_DIR}" lvm pvs --noheadings -o pv_name,vg_name \
                --config 'devices { use_devicesfile = 0 }' | awk -v vg="${POOL_VG}" '$2 == vg {print $1}')"
  [ "$(printf '%s\n' "${pv_lines}" | grep -c .)" -eq 1 ] && [ "$(readlink -f "${pv_lines}")" = "${POOL_DEVICE}" ] \
    || _pool_fatal "self-test: ${POOL_VG} must have exactly the physical volume ${POOL_DEVICE}; found: ${pv_lines:-none}"

  echo "+++ volume pool verified: ${POOL_DEVICE} PARTNAME=${POOL_LABEL}, PV, VG ${POOL_VG} with ${extent}-byte extents, autoactivation off"
}

POOL_DEVICE=""
if [ -n "${VOLUME_PARTITION}" ]; then
  [ -b "${VOLUME_PARTITION}" ] || _pool_fatal "${VOLUME_PARTITION} is not a block device"
  POOL_DEVICE="$(readlink -f "${VOLUME_PARTITION}")"
else
  mapfile -t _existing < <(_pool_partitions)
  [ "${#_existing[@]}" -le 1 ] \
    || _pool_fatal "${#_existing[@]} partitions carry the label ${POOL_LABEL}: ${_existing[*]}"
  [ "${#_existing[@]}" -eq 0 ] || POOL_DEVICE="/dev/${_existing[0]}"
fi

if [ -z "${POOL_DEVICE}" ]; then
  echo "no --volume-partition given and no partition is labelled ${POOL_LABEL}; skipping."
  echo "WARNING: this host has NO volume pool — a [vm.volume] workload cannot start here."
else
  for _tool in sfdisk blkdiscard blockdev udevadm lsblk blkid findmnt; do
    command -v "${_tool}" >/dev/null 2>&1 || _pool_fatal "${_tool} (util-linux) is required"
  done
  command -v lvm >/dev/null 2>&1 || \
    apt-get -o DPkg::Lock::Timeout=600 install -y --no-install-recommends lvm2
  POOL_LVM_DIR="$(mktemp -d /run/overdrive-pool-lvm.XXXXXX)"
  trap 'rm -rf "${POOL_LVM_DIR}"' EXIT
  [ -z "${VOLUME_PARTITION}" ] || _pool_converge
  _pool_verify
fi

# ---------------------------------------------------------------------------
log "VM data directory (reflink-capable)"
# ---------------------------------------------------------------------------
# P4 measures `cp --reflink=auto` of the rootfs per launch, and [D5]'s
# per-launch-copy design rests on the result. ext4 has NO FICLONE support, so
# on ext4 the measurement silently degrades to a full copy and you would
# wrongly conclude reflink does not help. XFS (reflink=1 is the mkfs default
# now) or btrfs is required for that number to mean anything.
#
# Formatting a disk is destructive and irreversible, so this NEVER auto-detects
# a device. Pass --data-disk explicitly or the step is skipped.
# The /srv/vm fstab line must name the CURRENT filesystem. A line left by an
# earlier filesystem (a re-format, a reinstall) would point at a UUID that no
# longer exists, so any other line for the mount point is replaced, not kept.
# nofail: a bad line must never block boot.
_ensure_data_fstab() {
  local want="UUID=${DATA_UUID} ${VM_DATA_DIR} xfs defaults,noatime,nofail 0 2"
  local have tmp
  have="$(awk -v mp="${VM_DATA_DIR}" '$1 !~ /^#/ && $2 == mp' /etc/fstab)"
  [ "${have}" = "${want}" ] && return 0
  tmp="$(mktemp)"
  awk -v mp="${VM_DATA_DIR}" '!($1 !~ /^#/ && $2 == mp)' /etc/fstab > "${tmp}"
  printf '%s\n' "${want}" >> "${tmp}"
  cat "${tmp}" > /etc/fstab
  rm -f "${tmp}"
  systemctl daemon-reload 2>/dev/null || true
  echo "fstab: ${VM_DATA_DIR} -> ${want}"
}

if [ -n "${DATA_DISK}" ]; then
  [ -b "${DATA_DISK}" ] || { echo "FATAL: ${DATA_DISK} is not a block device" >&2; exit 1; }

  # Reject a WHOLE DISK that has partitions. Passing /dev/sdb (rather than
  # /dev/sdb1) used to produce a silent disaster: `blkid /dev/sdb` exits 0 for
  # a bare partition TABLE, so the "already formatted" branch fired and mkfs
  # was skipped; then `blkid -s UUID` returned EMPTY, appending a malformed
  # fstab line with no device field, whose failed mount killed the script AND
  # persisted — so every later run died at the same place. Fail early instead.
  if [ "$(lsblk -no TYPE "${DATA_DISK}" | head -1)" = "disk" ] \
     && lsblk -no TYPE "${DATA_DISK}" | grep -q '^part$'; then
    echo "FATAL: ${DATA_DISK} is a whole disk with partitions." >&2
    echo "       Pass the PARTITION instead, e.g. ${DATA_DISK}1." >&2
    exit 1
  fi

  # Already converged? Re-running with the same args must be a no-op, not a
  # FATAL. The old mounted-check could not tell "mounted where I want it" from
  # "mounted somewhere unexpected", so the second run always died.
  if [ "$(findmnt -no TARGET -S "${DATA_DISK}" 2>/dev/null || true)" = "${VM_DATA_DIR}" ]; then
    echo "${DATA_DISK} already mounted at ${VM_DATA_DIR} ($(findmnt -no FSTYPE -T "${VM_DATA_DIR}")) — nothing to do"
    DATA_UUID="$(blkid -s UUID -o value "${DATA_DISK}" || true)"
    [ -z "${DATA_UUID}" ] || _ensure_data_fstab
  else
    if findmnt -S "${DATA_DISK}" >/dev/null 2>&1 || \
       lsblk -no MOUNTPOINT "${DATA_DISK}" | grep -q .; then
      echo "FATAL: ${DATA_DISK} (or a partition of it) is mounted elsewhere — refusing to format" >&2
      exit 1
    fi
    # Test for a filesystem TYPE, not blkid's exit status: on a GPT partition
    # `blkid -p` succeeds on the partition-table entry alone, so a blank
    # partition would read as formatted and never get its mkfs.
    if [ -n "$(blkid -p -u filesystem -s TYPE -o value "${DATA_DISK}" 2>/dev/null)" ]; then
      echo "NOTE: ${DATA_DISK} already carries a filesystem:"
      blkid "${DATA_DISK}"
      echo "      Re-formatting would destroy it. Skipping — wipe it by hand if intended."
    else
      echo "formatting ${DATA_DISK} as XFS with reflink=1"
      mkfs.xfs -m reflink=1 "${DATA_DISK}"
    fi

    DATA_UUID="$(blkid -s UUID -o value "${DATA_DISK}" || true)"
    if [ -z "${DATA_UUID}" ]; then
      echo "FATAL: ${DATA_DISK} has no filesystem UUID after mkfs — refusing to" >&2
      echo "       write an fstab entry with an empty device field." >&2
      exit 1
    fi
    mkdir -p "${VM_DATA_DIR}"
    _ensure_data_fstab
    mountpoint -q "${VM_DATA_DIR}" || mount "${VM_DATA_DIR}"
  fi
  chown "${BUILD_USER}" "${VM_DATA_DIR}"
else
  echo "no --data-disk given; skipping storage setup."
  echo "P4's reflink measurement needs XFS(reflink=1) or btrfs — ext4 has no FICLONE."
  mkdir -p "${VM_DATA_DIR}"; chown "${BUILD_USER}" "${VM_DATA_DIR}"
fi

# Prove reflink actually works where the probes will run.
log "reflink capability at ${VM_DATA_DIR}"
_probe="${VM_DATA_DIR}/.reflink-probe"
dd if=/dev/zero of="${_probe}" bs=1M count=8 status=none
if cp --reflink=always "${_probe}" "${_probe}.clone" 2>/dev/null; then
  echo "+++ FICLONE supported on $(findmnt -no FSTYPE -T "${VM_DATA_DIR}") — P4 can measure the real thing"
else
  echo "!!! FICLONE NOT supported on $(findmnt -no FSTYPE -T "${VM_DATA_DIR}")"
  echo "!!! P4 would measure a full copy and misreport [D5]. Use --data-disk."
fi
rm -f "${_probe}" "${_probe}.clone"

# ---------------------------------------------------------------------------
log "guest base image directory ${VM_DATA_DIR}/overdrive-testing"
# ---------------------------------------------------------------------------
# OVERDRIVE_METAL_KERNEL / OVERDRIVE_METAL_ROOTFS (.env.example) name
# kernel and rootfs.ext4 here, and a reinstall removes both with /srv/vm. The
# one producer is `stage_guest_base_image` (crates/overdrive-testing), run as
# root by infra/provision/common-user.sh once the guest programs are built.
# Only the directory is made here, owned by the build user.
install -d -o "${BUILD_USER}" "${VM_DATA_DIR}/overdrive-testing"

log "provisioning complete — now run infra/provision/common-user.sh as ${BUILD_USER}"
