//! V-4: depth. L0 (metal) -> L1 (test-kit guest, production create + kit's nested=on shim)
//! -> L2 (cloud-hypervisor started inside L1 with `--cpus boot=2,nested=on`)
//! -> L3 (cloud-hypervisor started inside L2, boots a busybox guest and powers it off).
//! Every level prints `uname -r`, its hardware-virtualisation CPU flags and a KVM ioctl probe.
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use overdrive_testing::guest_kit::{
    cid_bands, host_module_file, GuestFile, GuestImageSpec, GuestInit, GuestKit, ScriptedBootExtra,
    WorkDir,
};
use overdrive_testing::vm_fixture::default_staging_root;

const MODS: &[(&str, &str)] = &[
    ("drivers/crypto/ccp/ccp", "/lib/overdrive-testing/modules/ccp.ko"),
    ("virt/lib/irqbypass", "/lib/overdrive-testing/modules/irqbypass.ko"),
    ("arch/x86/kvm/kvm", "/lib/overdrive-testing/modules/kvm.ko"),
    ("arch/x86/kvm/kvm-amd", "/lib/overdrive-testing/modules/kvm-amd.ko"),
];

fn file(host: impl Into<PathBuf>, guest: &str, libs: bool) -> GuestFile {
    GuestFile { host: host.into(), guest: PathBuf::from(guest), with_shared_libraries: libs }
}

/// Shell fragment: a level reports itself.
const REPORT: &str = r#"report() {
  echo "== $1 uname -r: $($B uname -r)"
  FL=$($B grep -m1 '^flags' /proc/cpuinfo | $B tr ' ' '\n' | $B grep -x -e svm -e vmx | $B tr '\n' ' ')
  echo "== $1 hwvirt cpu flags: [$FL]"
}
loadkvm() {
  for m in ccp irqbypass kvm kvm-amd; do $B insmod /lib/overdrive-testing/modules/$m.ko; echo "== $1 insmod $m rc=$?"; done
  $B ls -l /dev/kvm
  /opt/kvmprobe; echo "== $1 kvmprobe exit=$?"
}
"#;

fn l3_init() -> String {
    format!(
        "#!/bin/busybox sh\nB=/bin/busybox\n$B mount -t proc proc /proc\n{REPORT}report L3\n$B poweroff -f\n"
    )
}

fn l2_init() -> String {
    format!(
        r#"#!/bin/busybox sh
B=/bin/busybox
$B mount -t proc proc /proc
$B mount -t sysfs sys /sys
$B mount -t devtmpfs dev /dev
{REPORT}report L2
loadkvm L2
echo "== L2 launching L3"
$B timeout 150 /usr/local/bin/cloud-hypervisor --kernel /boot/vmlinuz --disk path=/opt/l3.ext4,image_type=raw --cmdline "console=ttyS0 root=/dev/vda rw panic=1 init=/l3init.sh" --cpus boot=1 --memory size=128M --serial tty --console off
echo "== L3 VMM exit code=$?"
echo "== L2 script done"
$B poweroff -f
"#
    )
}

fn l1_script() -> String {
    format!(
        r#"exec >/dev/console 2>&1
B=/bin/busybox
{REPORT}report L1
loadkvm L1
echo "== L1 launching L2 with nested=on"
$B timeout 300 /usr/local/bin/cloud-hypervisor --kernel /boot/vmlinuz --disk path=/opt/l2.ext4,image_type=raw --cmdline "console=ttyS0 root=/dev/vda rw panic=1 init=/l2init.sh" --cpus boot=2,nested=on --memory size=512M --serial tty --console off
echo "== L2 VMM exit code=$?"
echo "== L1 script done"
"#
    )
}

fn script_file(dir: &Path, name: &str, body: &str) -> PathBuf {
    let p = dir.join(name);
    fs::write(&p, body).unwrap();
    fs::set_permissions(&p, fs::Permissions::from_mode(0o755)).unwrap();
    p
}

fn cmd_out(program: &str, args: &[&str]) -> String {
    Command::new(program)
        .args(args)
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned())
        .unwrap_or_else(|e| format!("<{e}>"))
}

fn main() {
    println!("# L0 uname -r: {}", cmd_out("uname", &["-r"]));
    println!("# L0 CPU: {}", cmd_out("sh", &["-c", "grep -m1 'model name' /proc/cpuinfo"]));
    // SAFETY: umask has no preconditions.
    unsafe { libc::umask(0o022) };
    let staging = default_staging_root();
    let kit = GuestKit::provision(&staging).expect("guest kit (run guest-kit-prepare)");
    let real_ch = kit.cloud_hypervisor_bin.clone();
    println!("# cloud-hypervisor: {} ({})", real_ch.display(), cmd_out(real_ch.to_str().unwrap(), &["--version"]));
    let work = WorkDir::create(&staging, "v4").expect("workdir");
    let dir = work.path().to_owned();
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o755)).unwrap();

    let busybox = file("/usr/bin/busybox", "/bin/busybox", false);
    let probe = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("kvmprobe/target/x86_64-unknown-linux-musl/release/kvmprobe");
    let mut mods = Vec::new();
    for (rel, g) in MODS {
        mods.push(host_module_file(&kit, &dir, rel, Path::new(g)).expect("module"));
    }
    let spec = |extra: Vec<GuestFile>| GuestImageSpec {
        init: GuestInit::ScriptedPeer,
        forwarder_module: false,
        loopback_module: false,
        extra,
    };

    // L3: busybox guest that reports itself and powers off.
    let l3_sh = script_file(&dir, "l3init.sh", &l3_init());
    let l3 = kit
        .image(&dir, "l3", &spec(vec![busybox.clone(), file(&l3_sh, "/l3init.sh", false)]))
        .expect("l3 image");

    // L2: runs L3. Carries cloud-hypervisor, kernel, modules, probe and the L3 image.
    let l2_sh = script_file(&dir, "l2init.sh", &l2_init());
    let mut l2_extra = vec![
        busybox.clone(),
        file(&l2_sh, "/l2init.sh", false),
        file(&real_ch, "/usr/local/bin/cloud-hypervisor", true),
        file(&kit.kernel_path, "/boot/vmlinuz", false),
        file(&probe, "/opt/kvmprobe", false),
        file(&l3.rootfs, "/opt/l3.ext4", false),
    ];
    l2_extra.extend(mods.iter().cloned());
    let l2 = kit.image(&dir, "l2", &spec(l2_extra)).expect("l2 image");

    // L1: the kit's scripted guest; carries the same plus the L2 image.
    let mut l1_extra = vec![
        busybox,
        file(&real_ch, "/usr/local/bin/cloud-hypervisor", true),
        file(&kit.kernel_path, "/boot/vmlinuz", false),
        file(&probe, "/opt/kvmprobe", false),
        file(&l2.rootfs, "/opt/l2.ext4", false),
    ];
    l1_extra.extend(mods);
    let l1 = kit
        .image(
            &dir,
            "l1",
            &GuestImageSpec {
                init: GuestInit::ScriptedPeer,
                forwarder_module: true,
                loopback_module: false,
                extra: l1_extra,
            },
        )
        .expect("l1 image");
    for (name, p) in [("l1", &l1.rootfs), ("l2", &l2.rootfs), ("l3", &l3.rootfs)] {
        println!("# image {name}: {} bytes", fs::metadata(p).map(|m| m.len()).unwrap_or(0));
    }

    let cid = cid_bands::FWD_GUEST_BOUNDARY.raw(2);
    let mut guest = kit
        .boot_scripted_with(
            &l1,
            cid,
            &dir.join("run"),
            &ScriptedBootExtra { memory_mib: Some(3072), vcpus: Some(4), ..Default::default() },
        )
        .unwrap_or_else(|e| panic!("L1 boot failed: {e}"));
    println!("# L1 booted (vsock peer connected, cid={cid})");
    let script = l1_script();
    let argv: Vec<&str> = vec!["/bin/busybox", "sh", "-c", &script];
    let t0 = std::time::Instant::now();
    let code = guest.peer().exec(&argv, Duration::from_secs(420));
    println!("# peer exec result: {code:?} after {:?}", t0.elapsed());
    println!("===== L1 console (full, includes L2 and L3 serial output) =====\n{}", guest.vm.console());
    let _ = guest.peer().exec(&["/bin/busybox", "reboot", "-f"], Duration::from_secs(5));
    let exit = guest.vm.wait_exit(Duration::from_secs(60));
    println!("# L0 VMM after guest reboot: {exit:?}");
}
