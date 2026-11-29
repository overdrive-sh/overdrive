//! V-1: a guest launched through the PRODUCTION confinement path
//! (`CloudHypervisorVmm::create` via `GuestKit::boot_scripted_with`: seccomp, landlock,
//! confined uid 4200, vhost-vsock, `--guest-reset-action exit-vmm`) with `--cpus boot=N,nested=on`.
//!
//! Arg 1: `nested` (the kit shim appends `,nested=on`, exactly the proposed launcher's argv) or
//! `control` (a wrapper strips `,nested=on` again, so the argv is what production passes today).
//! A wrapper BELOW the kit's own shim logs the final argv of the real cloud-hypervisor.
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use overdrive_testing::guest_app::{subcommand, GUEST_PEER_GUEST_PATH};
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

const INNER_INIT: &str = r#"#!/bin/busybox sh
B=/bin/busybox
$B mount -t proc proc /proc
FL=$($B grep -m1 '^flags' /proc/cpuinfo | $B tr ' ' '\n' | $B grep -x -e svm -e vmx | $B tr '\n' ' ')
echo "== INNER-GUEST booted: uname=$($B uname -r) hwvirt-flags=[$FL]"
$B poweroff -f
"#;

fn cmd_out(program: &str, args: &[&str]) -> String {
    Command::new(program)
        .args(args)
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned())
        .unwrap_or_else(|e| format!("<{e}>"))
}

fn main() {
    let mode = std::env::args().nth(1).unwrap_or_else(|| "nested".into());
    let strip = mode == "control";
    println!("# mode={mode}");
    println!("# L0 uname -r: {}", cmd_out("uname", &["-r"]));
    println!("# L0 CPU: {}", cmd_out("sh", &["-c", "grep -m1 'model name' /proc/cpuinfo"]));
    // SAFETY: umask has no preconditions.
    unsafe { libc::umask(0o022) };
    let staging = default_staging_root();
    let mut kit = GuestKit::provision(&staging).expect("guest kit (run guest-kit-prepare)");
    let real_ch = kit.cloud_hypervisor_bin.clone();
    println!("# real cloud-hypervisor: {}", real_ch.display());
    println!("# CH version: {}", cmd_out(real_ch.to_str().unwrap(), &["--version"]));
    let work = WorkDir::create(&staging, &format!("v1-{mode}")).expect("workdir");
    let dir = work.path().to_owned();
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o755)).unwrap();

    // Wrapper: sits BEHIND the kit's nested shim; logs the real cloud-hypervisor argv.
    let argv_log = dir.join("l0-vmm-argv.log");
    fs::write(&argv_log, "").unwrap();
    fs::set_permissions(&argv_log, fs::Permissions::from_mode(0o666)).unwrap();
    let wrapper = staging.join(format!("ch-argv-wrapper-{mode}"));
    let strip_loop = if strip {
        "for a in \"$@\"; do shift; case \"$a\" in *,nested=on) a=${a%,nested=on};; esac; set -- \"$@\" \"$a\"; done\n"
    } else {
        ""
    };
    fs::write(
        &wrapper,
        format!(
            "#!/bin/sh\n{strip_loop}{{ echo \"uid=$(id -u) argv:\"; printf '  %s\\n' \"$@\"; }} >> '{}'\nexec '{}' \"$@\"\n",
            argv_log.display(),
            real_ch.display()
        ),
    )
    .unwrap();
    fs::set_permissions(&wrapper, fs::Permissions::from_mode(0o755)).unwrap();
    kit.cloud_hypervisor_bin = wrapper;

    // Inner guest image (busybox init script), used as the inner microVM's rootfs.
    let init_sh = dir.join("l3init.sh");
    fs::write(&init_sh, INNER_INIT).unwrap();
    fs::set_permissions(&init_sh, fs::Permissions::from_mode(0o755)).unwrap();
    let busybox = file("/usr/bin/busybox", "/bin/busybox", false);
    let inner = kit
        .image(
            &dir,
            "inner",
            &GuestImageSpec {
                init: GuestInit::ScriptedPeer,
                forwarder_module: false,
                loopback_module: false,
                extra: vec![busybox.clone(), file(&init_sh, "/l3init.sh", false)],
            },
        )
        .expect("inner image");

    let probe = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("kvmprobe/target/x86_64-unknown-linux-musl/release/kvmprobe");
    let mut extra = vec![
        busybox,
        file(&real_ch, "/usr/local/bin/cloud-hypervisor", true),
        file(&kit.kernel_path, "/boot/vmlinuz", false),
        file(&probe, "/opt/kvmprobe", false),
        file(&inner.rootfs, "/opt/inner.ext4", false),
    ];
    let mut mod_paths = Vec::new();
    for (rel, g) in MODS {
        extra.push(host_module_file(&kit, &dir, rel, Path::new(g)).expect("module"));
        mod_paths.push((*g).to_owned());
    }
    let l1 = kit
        .image(
            &dir,
            "l1",
            &GuestImageSpec {
                init: GuestInit::ScriptedPeer,
                forwarder_module: true,
                loopback_module: false,
                extra,
            },
        )
        .expect("l1 image");

    let cid = cid_bands::FWD_GUEST_BOUNDARY.raw(if strip { 1 } else { 0 });
    let mut guest = kit
        .boot_scripted_with(
            &l1,
            cid,
            &dir.join("run"),
            &ScriptedBootExtra { memory_mib: Some(2048), vcpus: Some(4), ..Default::default() },
        )
        .unwrap_or_else(|e| panic!("L1 boot failed: {e}"));
    println!(
        "# L1 booted: scripted peer connected over vsock cid={cid} (vhost-vsock + production create path)"
    );
    let pid = guest.vm.pid().expect("vmm pid");
    println!("# L0 VMM pid={pid}");
    println!(
        "# L0 VMM /proc/pid/cmdline:\n  {}",
        fs::read(format!("/proc/{pid}/cmdline"))
            .map(|b| String::from_utf8_lossy(&b).replace('\0', "\n  "))
            .unwrap_or_default()
    );
    println!(
        "# L0 VMM /proc/pid/status:\n{}",
        cmd_out(
            "sh",
            &["-c", &format!("grep -E '^(Name|Uid|Gid|Groups|Seccomp|NoNewPrivs)' /proc/{pid}/status")]
        )
    );
    println!(
        "# L0 VMM argv as seen by the real cloud-hypervisor (wrapper log):\n{}",
        fs::read_to_string(&argv_log).unwrap_or_default()
    );

    let script = r#"exec >/dev/console 2>&1
B=/bin/busybox
echo "== L1 uname -r: $($B uname -r)"
$B grep -m1 'model name' /proc/cpuinfo
FL=$($B grep -m1 '^flags' /proc/cpuinfo | $B tr ' ' '\n' | $B grep -x -e svm -e vmx | $B tr '\n' ' ')
echo "== L1 hwvirt cpu flags: [$FL]"
for m in ccp irqbypass kvm kvm-amd; do $B insmod /lib/overdrive-testing/modules/$m.ko; echo "== insmod $m rc=$?"; done
echo "== L1 /proc/modules (kvm*):"; $B grep -E '^(kvm|irqbypass|ccp)' /proc/modules
echo "== L1 /dev/kvm:"; $B ls -l /dev/kvm
echo "== L1 kvmprobe:"; /opt/kvmprobe; echo "== kvmprobe exit=$?"
echo "== L1 launching inner microVM"
$B timeout 120 /usr/local/bin/cloud-hypervisor --kernel /boot/vmlinuz --disk path=/opt/inner.ext4,image_type=raw --cmdline "console=ttyS0 root=/dev/vda rw panic=1 init=/l3init.sh" --cpus boot=1 --memory size=128M --serial tty --console off
echo "== INNER VMM exit code=$?"
echo "== L1 script done"
"#;
    let _ = (GUEST_PEER_GUEST_PATH, subcommand::RUN_WITH_MODULES, &mod_paths);
    let argv: Vec<&str> = vec!["/bin/busybox", "sh", "-c", script];
    let code = guest.peer().exec(&argv, Duration::from_secs(240));
    println!("# peer exec result: {code:?}");
    println!("===== L1 console (full) =====\n{}", guest.vm.console());

    // Guest reboot must end the VMM (--guest-reset-action exit-vmm).
    println!("# sending `busybox reboot -f` to L1");
    let _ = guest.peer().exec(&["/bin/busybox", "reboot", "-f"], Duration::from_secs(5));
    let exit = guest.vm.wait_exit(Duration::from_secs(60));
    println!("# L0 VMM after guest reboot: {exit:?}");
    println!("===== L1 console tail after reboot =====\n{}", guest.vm.console_tail(1500));
}
