#!/usr/bin/env bash
# One-off disk layout for the DatabaseMart metal host (baremetal-noxv).
# Runs ON the box, as root, BEFORE infra/metal/bootstrap.sh.
#
#   sudo bash databasemart-disks.sh            # dry run: checks + prints the plan
#   sudo bash databasemart-disks.sh --apply    # does it
#
# Target layout:
#   120 GB SSD (root)                 OS, untouched
#   4 TB NVMe + 2 TB NVMe (801299)    one LVM linear volume, XFS, mounted at /home
#                                     (remote checkouts and target/ dirs live under $HOME)
#   2 TB NVMe (803363)                wiped blank, for provision.sh
#                                     --second-disk ... --pool-size 100G
#   8 TB HDD                          existing ext4 remounted at /srv/archive (nofail)
#
# The provider pre-formatted every non-root disk as whole-disk ext4 and mounted
# three of them at /nvme0n1-disk, /nvme1n1-disk and /sda-disk (with names that
# do not match the devices). This script refuses to wipe any of them unless its
# filesystem holds nothing but lost+found, removes those mounts and their fstab
# lines, then builds the layout above.
#
# Re-runnable: each step observes the current state and does only what is
# missing. A disk in an unexpected state stops the script before anything
# destructive happens.
set -euo pipefail

HOME_A=/dev/disk/by-id/nvme-WD_Blue_SN5100_4TB_254021801371   # 4 TB, /home member
HOME_B=/dev/disk/by-id/nvme-WD_Blue_SN5000_2TB_250622801299   # 2 TB, /home member
POOL_DISK=/dev/disk/by-id/nvme-WD_Blue_SN5000_2TB_250622803363 # 2 TB, for provision.sh
ARCHIVE_DISK=/dev/disk/by-id/ata-WDC_WD80EZAZ-11TDBA0_2TGL2JND # 8 TB HDD
ARCHIVE_UUID=f40bd960-f2cb-4d93-a7c0-697f712af96d             # its existing ext4
PROVIDER_MOUNTS=(/nvme0n1-disk /nvme1n1-disk /sda-disk)

HOME_VG=ovdhome     # must differ from provision.sh's pool group "overdrive"
HOME_LV=home
HOME_LV_DEV="/dev/${HOME_VG}/${HOME_LV}"
HOME_LV_MAPPER="/dev/mapper/${HOME_VG}-${HOME_LV}"
HOME_PART_LABEL=overdrive-home
LVM_TYPE_GUID=E6D6D379-F507-44C2-A23C-238F2A3DF928           # GPT "Linux LVM"
ARCHIVE_MNT=/srv/archive
STAGING=/mnt/ovdhome-staging
PROBE=/mnt/ovd-empty-probe
COPY_MARKER=.ovdhome-copy-complete

APPLY=0
case "${1:-}" in
  --apply) APPLY=1 ;;
  "") ;;
  *) echo "usage: $0 [--apply]" >&2; exit 64 ;;
esac

log()   { printf '\n== %s\n' "$*"; }
fatal() { echo "FATAL: $*" >&2; exit 1; }
run()   { echo "+ $*"; if [ "${APPLY}" -eq 1 ]; then "$@"; fi; }

# Count of partitions, filesystem signature and partition-table type of a disk.
nparts() { lsblk -nlo TYPE "$1" | grep -c '^part$' || true; }
fstype() { blkid -p -o value -s TYPE "$1" 2>/dev/null || true; }
pttype() { blkid -p -o value -s PTTYPE "$1" 2>/dev/null || true; }
has_label() { lsblk -nlo PARTLABEL "$1" | grep -qx "$2"; }
fstab_append() {  # <line>  (keeps the previous last line intact)
  [ -z "$(tail -c1 /etc/fstab)" ] || echo >> /etc/fstab
  echo "$1" >> /etc/fstab
}
fstab_has() { awk -v m="$1" '!/^[[:space:]]*#/ && $2==m{f=1} END{exit !f}' /etc/fstab; }

# Refuse to destroy a filesystem that holds anything besides lost+found.
# Reads it where it is already mounted, or mounts it read-only without
# journal replay. Runs in the dry run too: a read-only mount changes nothing.
assert_empty_fs() {  # <device> <name>
  local dev="$1" name="$2" mnt extra
  mnt="$(findmnt -rno TARGET -S "${dev}" | head -1 || true)"
  if [ -z "${mnt}" ]; then
    mkdir -p "${PROBE}"
    mount -o ro,noload "${dev}" "${PROBE}" || fatal "${name}: cannot mount ${dev} read-only to check it is empty"
    mnt="${PROBE}"
  fi
  local ok=1
  extra="$(find "${mnt}" -mindepth 1 -maxdepth 1 ! -name lost+found -printf '%f ' \
           && { [ ! -d "${mnt}/lost+found" ] || find "${mnt}/lost+found" -mindepth 1 -maxdepth 1 -printf 'lost+found/%f '; })" || ok=0
  if [ "${mnt}" = "${PROBE}" ]; then umount "${PROBE}"; rmdir "${PROBE}"; fi
  [ "${ok}" -eq 1 ] || fatal "${name}: cannot list ${dev} — not wiping a filesystem it cannot read"
  [ -z "${extra}" ] || fatal "${name}: ${dev} is not empty (${extra}) — not wiping it"
  echo "${name}: ${dev} holds nothing but lost+found"
}

[ "$(id -u)" -eq 0 ] || fatal "must run as root"
cd /   # never hold /home or a provider mount open ourselves

# --------------------------------------------------------------------------
log "preflight"
# --------------------------------------------------------------------------
for t in pvcreate vgcreate lvcreate lvs vgs sgdisk mkfs.xfs wipefs rsync blkid findmnt partx udevadm; do
  command -v "$t" >/dev/null || fatal "missing tool: $t"
done

ROOT_SRC="$(findmnt -no SOURCE /)"
ROOT_DISK="/dev/$(lsblk -ndo PKNAME "${ROOT_SRC}")"
[ "${ROOT_DISK}" != "/dev/" ] || fatal "cannot resolve the disk behind / (${ROOT_SRC})"
echo "root: ${ROOT_SRC} on ${ROOT_DISK}"

declare -A DEV
for name in HOME_A HOME_B POOL_DISK ARCHIVE_DISK; do
  link="${!name}"
  [ -b "${link}" ] || fatal "${name}: ${link} is not a block device"
  d="$(readlink -f "${link}")"
  [ "$(lsblk -dno TYPE "${d}")" = disk ] || fatal "${name}: ${d} is not a whole disk"
  [ "${d}" != "${ROOT_DISK}" ] || fatal "${name}: ${d} is the root disk"
  DEV[${name}]="${d}"
  echo "${name}: ${link} -> ${d} ($(lsblk -dno SIZE,MODEL "${d}"))"
done
[ "$(printf '%s\n' "${DEV[@]}" | sort -u | wc -l)" -eq 4 ] || fatal "two names resolve to the same disk"

[ "$(blkid -p -o value -s UUID "${DEV[ARCHIVE_DISK]}" 2>/dev/null || true)" = "${ARCHIVE_UUID}" ] \
  || fatal "${DEV[ARCHIVE_DISK]} does not carry the expected ext4 ${ARCHIVE_UUID}"

# State of /home.
HOME_MOUNTED=0
[ "$(findmnt -no SOURCE /home 2>/dev/null || true)" = "${HOME_LV_MAPPER}" ] && HOME_MOUNTED=1
LV_EXISTS=0
lvs "${HOME_LV_DEV}" >/dev/null 2>&1 && LV_EXISTS=1
echo "/home on ${HOME_LV_DEV}: mounted=${HOME_MOUNTED} lv-exists=${LV_EXISTS}"

# State of the pool disk.
POOL_PROVISIONED=0
if [ "$(nparts "${DEV[POOL_DISK]}")" -eq 2 ] && has_label "${DEV[POOL_DISK]}" overdrive-data; then
  POOL_PROVISIONED=1
  echo "pool disk already carries provision.sh's layout"
fi

# Anything still to be wiped must be empty.
for name in HOME_A HOME_B POOL_DISK; do
  d="${DEV[${name}]}"
  [ "$(nparts "${d}")" -eq 0 ] && [ "$(fstype "${d}")" = ext4 ] && assert_empty_fs "${d}" "${name}"
done

if [ "${HOME_MOUNTED}" -eq 0 ]; then
  others="$(for p in /proc/[0-9]*; do
              [ "${p##*/}" = "$$" ] && continue
              c="$(readlink "${p}/cwd" 2>/dev/null || true)"
              case "${c}" in /home|/home/*) echo "${p##*/}:$(cat "${p}/comm" 2>/dev/null)";; esac
            done | tr '\n' ' ')"
  [ -z "${others}" ] || echo "note: processes with cwd under /home (their later writes stay on the old /home): ${others}"
fi

# --------------------------------------------------------------------------
log "1. remove the provider's mounts and fstab lines"
# --------------------------------------------------------------------------
for m in "${PROVIDER_MOUNTS[@]}"; do
  findmnt -rno TARGET "${m}" >/dev/null 2>&1 && run umount "${m}"
done
if awk -v m="${PROVIDER_MOUNTS[*]}" 'BEGIN{n=split(m,a," ");for(i=1;i<=n;i++)s[a[i]]=1} !/^[[:space:]]*#/ && ($2 in s){f=1} END{exit !f}' /etc/fstab; then
  echo "+ back up /etc/fstab and drop its lines for: ${PROVIDER_MOUNTS[*]}"
  if [ "${APPLY}" -eq 1 ]; then
    cp -a /etc/fstab "/etc/fstab.bak.$(date +%Y%m%d%H%M%S)"
    tmp="$(mktemp /etc/fstab.XXXXXX)"
    awk -v m="${PROVIDER_MOUNTS[*]}" 'BEGIN{n=split(m,a," ");for(i=1;i<=n;i++)s[a[i]]=1} /^[[:space:]]*#/ || !($2 in s)' /etc/fstab > "${tmp}"
    chmod 644 "${tmp}"; mv "${tmp}" /etc/fstab
  fi
else
  echo "no provider fstab lines left"
fi
for m in "${PROVIDER_MOUNTS[@]}"; do
  if [ -d "${m}" ] && ! findmnt -rno TARGET "${m}" >/dev/null 2>&1 && [ -z "$(ls -A "${m}" 2>/dev/null)" ]; then
    run rmdir "${m}"
  fi
done

if [ "${APPLY}" -eq 1 ]; then
  # Disks we may still wipe or repartition must be unmounted now.
  for name in HOME_A HOME_B POOL_DISK; do
    d="${DEV[${name}]}"
    [ "${name}" = POOL_DISK ] && [ "${POOL_PROVISIONED}" -eq 1 ] && continue
    [ "${name}" != POOL_DISK ] && [ "${LV_EXISTS}" -eq 1 ] && continue
    if lsblk -nlo MOUNTPOINTS "${d}" | grep -q .; then
      fatal "${name} ${d} is still mounted: $(lsblk -nlo MOUNTPOINTS "${d}" | tr '\n' ' ')"
    fi
  done
fi

# --------------------------------------------------------------------------
log "2. pool disk: wipe to blank for provision.sh --second-disk"
# --------------------------------------------------------------------------
d="${DEV[POOL_DISK]}"
parts="$(nparts "${d}")"; sig="$(fstype "${d}")"; pt="$(pttype "${d}")"
if [ "${POOL_PROVISIONED}" -eq 1 ]; then
  echo "${d} already provisioned — leaving it"
elif [ "${parts}" -eq 0 ] && [ -z "${sig}" ] && [ -z "${pt}" ]; then
  echo "${d} is already blank"
elif [ "${parts}" -eq 0 ] && [ "${sig}" = ext4 ] && [ -z "${pt}" ]; then
  run wipefs -a "${d}"
else
  fatal "${d} is in an unexpected state (partitions=${parts}, signature=${sig:-none}, table=${pt:-none}) — not wiping"
fi

# --------------------------------------------------------------------------
log "3. /home volume: LVM linear over ${DEV[HOME_A]} + ${DEV[HOME_B]}, XFS"
# --------------------------------------------------------------------------
part_of() { lsblk -nlpo NAME,TYPE "$1" | awk '$2=="part"{print $1; exit}'; }

if [ "${LV_EXISTS}" -eq 0 ]; then
  PVS=()
  for name in HOME_A HOME_B; do
    d="${DEV[${name}]}"
    parts="$(nparts "${d}")"; sig="$(fstype "${d}")"; pt="$(pttype "${d}")"
    if [ "${parts}" -eq 1 ] && has_label "${d}" "${HOME_PART_LABEL}"; then
      echo "${d} already partitioned for ${HOME_VG}"
    elif [ "${parts}" -eq 0 ] && { [ -z "${pt}" ] || [ "${pt}" = gpt ]; } && { [ -z "${sig}" ] || [ "${sig}" = ext4 ]; }; then
      # (an empty GPT is what an interrupted earlier run leaves after sgdisk --clear)
      [ -z "${sig}" ] || run wipefs -a "${d}"
      run sgdisk --clear "${d}"
      run sgdisk -n "1:0:0" -t "1:${LVM_TYPE_GUID}" -c "1:${HOME_PART_LABEL}" "${d}"
      run partx --update "${d}"
      run udevadm settle
    else
      fatal "${d} is in an unexpected state (partitions=${parts}, signature=${sig:-none}, table=${pt:-none})"
    fi
    if [ "${APPLY}" -eq 1 ]; then
      p="$(part_of "${d}")"; [ -n "${p}" ] || fatal "no partition on ${d} after sgdisk"
    else
      p="${d}<partition 1>"
    fi
    PVS+=("${p}")
  done
  if ! vgs "${HOME_VG}" >/dev/null 2>&1; then
    for p in "${PVS[@]}"; do run pvcreate -y "${p}"; done
    run vgcreate "${HOME_VG}" "${PVS[@]}"
  fi
  run lvcreate -y -n "${HOME_LV}" -l 100%FREE "${HOME_VG}"
fi

if [ "${HOME_MOUNTED}" -eq 1 ]; then
  echo "/home is already on ${HOME_LV_DEV}"
else
  lvfs="$( [ "${APPLY}" -eq 1 ] && blkid -o value -s TYPE "${HOME_LV_DEV}" 2>/dev/null || true)"
  if [ -z "${lvfs}" ]; then
    run mkfs.xfs -L ovdhome "${HOME_LV_DEV}"
  elif [ "${lvfs}" != xfs ]; then
    fatal "${HOME_LV_DEV} has a ${lvfs} filesystem, expected xfs"
  fi

  # Copy the current /home in until a completed copy is recorded. The marker is
  # written only after rsync succeeds: with it, the volume is the live /home and
  # the root-fs copy is older, so it is never copied over again; without it, a
  # partial copy from an interrupted run is completed from the root fs.
  run mkdir -p "${STAGING}"
  findmnt -rno TARGET "${STAGING}" >/dev/null 2>&1 || run mount "${HOME_LV_DEV}" "${STAGING}"
  if [ "${APPLY}" -eq 1 ] && [ -e "${STAGING}/${COPY_MARKER}" ]; then
    echo "${HOME_LV_DEV} holds a completed copy — not copying the root-fs /home over it"
  else
    run rsync -aHAXx --numeric-ids /home/ "${STAGING}/"
    run touch "${STAGING}/${COPY_MARKER}"
  fi
  run umount "${STAGING}"
  run rmdir "${STAGING}"

  if fstab_has /home; then
    if [ "${APPLY}" -eq 1 ]; then
      uuid="$(blkid -o value -s UUID "${HOME_LV_DEV}")"
      awk -v u="UUID=${uuid}" '!/^[[:space:]]*#/ && $2=="/home" && $1!=u{f=1} END{exit !f}' /etc/fstab \
        && fatal "/etc/fstab has a /home line for something other than ${HOME_LV_DEV}"
    fi
    echo "fstab already mounts ${HOME_LV_DEV} at /home"
  else
    if [ "${APPLY}" -eq 1 ]; then
      uuid="$(blkid -o value -s UUID "${HOME_LV_DEV}")"
      [ -n "${uuid}" ] || fatal "no UUID on ${HOME_LV_DEV}"
      fstab_append "UUID=${uuid} /home xfs defaults,noatime,nofail 0 2"
    fi
    echo "+ fstab: UUID=<${HOME_LV_DEV}> /home xfs defaults,noatime,nofail 0 2"
  fi
  run systemctl daemon-reload
  run mount /home
fi

# --------------------------------------------------------------------------
log "4. archive disk at ${ARCHIVE_MNT}"
# --------------------------------------------------------------------------
if ! fstab_has "${ARCHIVE_MNT}"; then
  if [ "${APPLY}" -eq 1 ]; then
    fstab_append "UUID=${ARCHIVE_UUID} ${ARCHIVE_MNT} ext4 defaults,noatime,nofail 0 2"
  fi
  echo "+ fstab: UUID=${ARCHIVE_UUID} ${ARCHIVE_MNT} ext4 defaults,noatime,nofail 0 2"
fi
[ -d "${ARCHIVE_MNT}" ] || run mkdir -p "${ARCHIVE_MNT}"
if ! findmnt -rno TARGET "${ARCHIVE_MNT}" >/dev/null 2>&1; then
  run systemctl daemon-reload
  run mount "${ARCHIVE_MNT}"
fi

# --------------------------------------------------------------------------
log "5. never offer a release upgrade (the host stays on 26.04 / kernel 7.0)"
# --------------------------------------------------------------------------
RU=/etc/update-manager/release-upgrades
if [ ! -f "${RU}" ]; then
  echo "${RU} absent — no release upgrader installed, nothing to switch off"
elif grep -qx 'Prompt=never' "${RU}"; then
  echo "already Prompt=never"
elif grep -q '^Prompt=' "${RU}"; then
  run sed -i 's/^Prompt=.*/Prompt=never/' "${RU}"
else
  echo "note: ${RU} has no Prompt= line — set Prompt=never under [DEFAULT] by hand"
fi

# --------------------------------------------------------------------------
log "result"
# --------------------------------------------------------------------------
if [ "${APPLY}" -eq 1 ]; then
  lsblk -o NAME,SIZE,TYPE,FSTYPE,MOUNTPOINTS,PARTLABEL
  df -hT /home "${ARCHIVE_MNT}"
  findmnt --verify || true
  command -v lvmdevices >/dev/null && { echo "lvm devices file:"; lvmdevices 2>&1 | sed 's/^/  /'; } || true
  echo
  echo "Next: apt full-upgrade + reboot. After the reboot, check that"
  echo "  findmnt /home  shows ${HOME_LV_MAPPER}  (nofail hides a failed mount)"
  echo "then from the laptop:"
  echo "  infra/metal/bootstrap.sh administrator@<ip> --second-disk ${POOL_DISK} --pool-size 100G"
else
  echo "dry run — nothing changed. Re-run with --apply."
fi
