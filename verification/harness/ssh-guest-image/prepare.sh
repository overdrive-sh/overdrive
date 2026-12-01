#!/usr/bin/env bash
# Build the bring-your-own sshd guest image used by the operator-tunnel captures
# (E19-E22) on qualified native metal. Reproducible from pinned inputs:
#
#   1. the service-kind VM bundle's prepare.sh materializes the private kernel,
#      rootfs (with the production overdrive-init as /sbin/init and the forwarder
#      module closure), serve data/config/credentials under
#      /srv/vm/overdrive-testing/svm-e08 (the guest contract for every VM spec);
#   2. that rootfs is grown to 3 GiB (sparse) and an Alpine minirootfs (pinned
#      version + sha256) with openssh-server, openssh-client (scp), openssh-sftp-
#      server is unpacked over it; host keys are generated at build time;
#   3. root logs in with a per-run ed25519 key (generated here, never reused);
#      password authentication is off;
#   4. overdrive-init and the static modprobe are re-installed over the Alpine
#      links of the same names;
#   5. herdr (pinned release, static binary) is installed at /usr/local/bin/herdr
#      in the guest, and on the host side under $OUTPUT_ROOT/bin for E21.
#
# The guest command a Service spec runs is /bin/sh /opt/overdrive/ssh-box-start.sh,
# which mounts devpts and execs `sshd -D -e` (port 22).
#
# Nothing is written outside $OUTPUT_ROOT. `cleanup` removes only that tree
# (through the base bundle's marker-checked cleanup).
set -euo pipefail

IMAGE_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
readonly IMAGE_DIR
REPO_ROOT="$(cd "$IMAGE_DIR/../../.." && pwd)"
readonly REPO_ROOT
readonly BASE_PREPARE="$REPO_ROOT/examples/service-kind-vm-workloads/prepare.sh"
readonly OUTPUT_ROOT="/srv/vm/overdrive-testing/svm-e08"
readonly ROOTFS="$OUTPUT_ROOT/rootfs.ext4"
readonly MOUNT_DIR="$OUTPUT_ROOT/mnt"
readonly STAGE="$OUTPUT_ROOT/alpine-stage"
readonly SSH_DIR="$OUTPUT_ROOT/ssh"
readonly HOST_BIN="$OUTPUT_ROOT/bin"
readonly OVERDRIVE_INIT="$REPO_ROOT/target/x86_64-unknown-linux-musl/release/overdrive-init"
readonly ROOTFS_SIZE="3G"

readonly ALPINE_VERSION="3.24.4"
readonly ALPINE_URL="https://dl-cdn.alpinelinux.org/alpine/v3.24/releases/x86_64/alpine-minirootfs-${ALPINE_VERSION}-x86_64.tar.gz"
readonly ALPINE_SHA256="cdaa38cb8de3537967ee5b6c9b6cd00cc962da2b018e6eea48696bb274923012"
readonly HERDR_VERSION="v0.9.5"
readonly HERDR_URL="https://github.com/herdrdev/herdr/releases/download/${HERDR_VERSION}/herdr-linux-x86_64"
readonly HERDR_SHA256="14d9e8bc8b4a9e0118d77c32266f76d461f09b40342eb23752960bd89f59929d"

LOOP_DEVICE=""
INSTALLING=0

die() { echo "ssh-guest-image prepare: $*" >&2; exit 1; }

unmount_rootfs() {
  local failed=0
  if mountpoint -q "$MOUNT_DIR"; then timeout 15s umount "$MOUNT_DIR" || failed=1; fi
  if [[ -n "$LOOP_DEVICE" ]] && losetup "$LOOP_DEVICE" >/dev/null 2>&1; then
    timeout 15s losetup -d "$LOOP_DEVICE" || failed=1
  fi
  LOOP_DEVICE=""
  return "$failed"
}

on_install_exit() {
  local rc=$?
  trap - EXIT HUP INT TERM
  unmount_rootfs || rc=1
  if [[ "$rc" -ne 0 && "$INSTALLING" -eq 1 ]]; then "$BASE_PREPARE" cleanup || true; fi
  exit "$rc"
}

fetch_verified() { # url sha256 dest
  curl -fsSL --retry 3 --max-time 300 -o "$3" "$1"
  [[ "$(sha256sum "$3" | awk '{print $1}')" == "$2" ]] || die "sha256 mismatch for $1"
}

build_stage() {
  install -d -m 0755 "$STAGE"
  fetch_verified "$ALPINE_URL" "$ALPINE_SHA256" "$OUTPUT_ROOT/alpine-minirootfs.tar.gz"
  tar -xzf "$OUTPUT_ROOT/alpine-minirootfs.tar.gz" -C "$STAGE"
  # Device nodes the apk post-install scripts and ssh-keygen need inside the
  # chroot; the guest's devtmpfs overmounts /dev at boot.
  mknod -m 666 "$STAGE/dev/null" c 1 3
  mknod -m 666 "$STAGE/dev/urandom" c 1 9
  mknod -m 666 "$STAGE/dev/random" c 1 8
  cp /etc/resolv.conf "$STAGE/etc/resolv.conf"
  chroot "$STAGE" /sbin/apk add --no-cache openssh-server openssh-client openssh-sftp-server
  chroot "$STAGE" /usr/bin/ssh-keygen -A
  [[ -x "$STAGE/usr/lib/ssh/sftp-server" ]] || die "sftp-server missing in the stage"
  chroot "$STAGE" /usr/sbin/sshd -V 2>&1 | head -1 >"$OUTPUT_ROOT/guest-sshd-version" || true
  chroot "$STAGE" /sbin/apk info -v openssh-server openssh-client openssh-sftp-server \
    >"$OUTPUT_ROOT/guest-packages"

  # Per-run client key, authorized for root; password logins are off.
  install -d -m 0700 "$SSH_DIR"
  ssh-keygen -q -t ed25519 -N '' -C "tunnel-capture-$(date -u +%Y%m%dT%H%M%SZ)" -f "$SSH_DIR/id_ed25519"
  install -d -m 0700 "$STAGE/root/.ssh"
  install -m 0600 "$SSH_DIR/id_ed25519.pub" "$STAGE/root/.ssh/authorized_keys"
  # The guest's host public key, kept host-side so a runner can write a
  # known_hosts entry for each Service name it uses (the operator "has connected
  # to it before"); the capture never relies on trust-on-first-use.
  awk '{print $1" "$2}' "$STAGE/etc/ssh/ssh_host_ed25519_key.pub" >"$SSH_DIR/host_key.pub"
  chmod 0644 "$SSH_DIR/host_key.pub"

  cat >"$STAGE/etc/ssh/sshd_config" <<'CONF'
Port 22
HostKey /etc/ssh/ssh_host_ed25519_key
PermitRootLogin prohibit-password
PasswordAuthentication no
KbdInteractiveAuthentication no
PubkeyAuthentication yes
PrintMotd no
Banner /etc/ssh/banner
Subsystem sftp /usr/lib/ssh/sftp-server
CONF
  printf 'herdr-box: overdrive VM guest, sshd reached through the operator tunnel\n' >"$STAGE/etc/ssh/banner"
  install -d -m 0755 "$STAGE/opt/overdrive" "$STAGE/work"
  install -m 0755 "$IMAGE_DIR/ssh-box-start.sh" "$STAGE/opt/overdrive/ssh-box-start.sh"
  rm -f "$STAGE/dev/null" "$STAGE/dev/urandom" "$STAGE/dev/random" "$STAGE/etc/resolv.conf"

  install -d -m 0755 "$HOST_BIN"
  fetch_verified "$HERDR_URL" "$HERDR_SHA256" "$HOST_BIN/herdr"
  chmod 0755 "$HOST_BIN/herdr"
  install -d -m 0755 "$STAGE/usr/local/bin"
  install -m 0755 "$HOST_BIN/herdr" "$STAGE/usr/local/bin/herdr"
}

prepare() {
  [[ "$(id -u)" -eq 0 ]] || die "must run as root on metal"
  for c in curl tar chroot mknod ssh-keygen e2fsck resize2fs truncate losetup mount; do
    command -v "$c" >/dev/null 2>&1 || die "required command is unavailable: $c"
  done
  [[ -x "$OVERDRIVE_INIT" ]] || die "guest kit not prepared: $OVERDRIVE_INIT (cargo xtask guest-kit-prepare)"
  "$BASE_PREPARE" prepare
  INSTALLING=1
  trap on_install_exit EXIT
  trap 'exit 130' HUP INT TERM
  build_stage

  truncate -s "$ROOTFS_SIZE" "$ROOTFS"
  LOOP_DEVICE="$(losetup --find --show "$ROOTFS")"
  e2fsck -fy "$LOOP_DEVICE" >/dev/null || [[ $? -le 1 ]] || die "e2fsck failed"
  resize2fs "$LOOP_DEVICE" >/dev/null
  timeout 15s mount "$LOOP_DEVICE" "$MOUNT_DIR"
  tar -C "$STAGE" -cf - . | tar -C "$MOUNT_DIR" -xpf -
  # The Alpine tree carries /sbin/init and /sbin/modprobe as links to dynamic
  # busybox; the guest contract needs the production init and a static modprobe.
  rm -f "$MOUNT_DIR/sbin/init" "$MOUNT_DIR/sbin/modprobe"
  install -m 0755 "$OVERDRIVE_INIT" "$MOUNT_DIR/sbin/init"
  install -m 0755 /usr/bin/busybox "$MOUNT_DIR/sbin/modprobe"
  cmp -s "$OVERDRIVE_INIT" "$MOUNT_DIR/sbin/init" || die "guest /sbin/init is not overdrive-init"
  file "$MOUNT_DIR/sbin/modprobe" | grep -Eq 'statically linked|static-pie linked' || die "guest modprobe is not static"
  [[ -f "$MOUNT_DIR/lib/overdrive/ovd_fwd.ko" ]] || die "guest forwarder module is absent after the overlay"
  [[ -x "$MOUNT_DIR/bin/sh" && -x "$MOUNT_DIR/usr/sbin/sshd" && -x "$MOUNT_DIR/usr/local/bin/herdr" ]] \
    || die "guest is missing /bin/sh, sshd or herdr"
  df -h "$MOUNT_DIR" | tail -1 >"$OUTPUT_ROOT/guest-df"
  sync
  unmount_rootfs || die "bounded rootfs unmount/loop detach failed"
  rm -rf "$STAGE"
  INSTALLING=0
  trap - EXIT HUP INT TERM
  echo "prepared ssh guest image at $OUTPUT_ROOT (alpine $ALPINE_VERSION, herdr $HERDR_VERSION)"
}

case "${1:-}" in
  prepare) prepare ;;
  cleanup) "$BASE_PREPARE" cleanup ;;
  *) die 'usage: prepare.sh prepare|cleanup' ;;
esac
