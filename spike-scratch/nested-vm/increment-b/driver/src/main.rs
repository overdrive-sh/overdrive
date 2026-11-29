use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use overdrive_testing::guest_kit::{
    host_module_file, GuestFile, GuestImageSpec, GuestInit, GuestKit, ScriptedBootExtra, WorkDir,
};
use overdrive_testing::vm_fixture::default_staging_root;

fn main() {
    let probe = PathBuf::from(std::env::args().nth(1).expect("probe path"));
    let staging = default_staging_root();
    let kit = GuestKit::provision(&staging).expect("kit");
    let work = WorkDir::create(&staging, "nv-spike").expect("work");
    // L2 rootfs: probe as /init.
    let l2dir = work.path().join("l2root");
    std::fs::create_dir_all(l2dir.join("dev")).unwrap();
    std::fs::create_dir_all(l2dir.join("proc")).unwrap();
    std::fs::copy(&probe, l2dir.join("init")).unwrap();
    let rootfs = work.path().join("l2.ext4");
    assert!(Command::new("truncate").args(["-s", "16M"]).arg(&rootfs).status().unwrap().success());
    let st = Command::new("mkfs.ext4").args(["-q", "-F", "-d"]).arg(&l2dir).arg(&rootfs).status().unwrap();
    assert!(st.success(), "mkfs.ext4");
    let mut extra = vec![
        GuestFile { host: probe.clone(), guest: "/usr/bin/nvprobe".into(), with_shared_libraries: false },
        GuestFile { host: kit.cloud_hypervisor_bin.clone(), guest: "/usr/bin/cloud-hypervisor".into(), with_shared_libraries: true },
        GuestFile { host: kit.kernel_path.clone(), guest: "/l2/kernel".into(), with_shared_libraries: false },
        GuestFile { host: rootfs, guest: "/l2/rootfs.ext4".into(), with_shared_libraries: false },
    ];
    for (rel, name) in [
        ("virt/lib/irqbypass", "irqbypass"), ("drivers/crypto/ccp/ccp", "ccp"),
        ("arch/x86/kvm/kvm", "kvm"), ("arch/x86/kvm/kvm-amd", "kvm-amd"),
    ] {
        extra.push(host_module_file(&kit, work.path(), rel, Path::new(&format!("/lib/nv/{name}.ko"))).expect("module"));
    }
    let image = kit.image(work.path(), "nv-l1", &GuestImageSpec {
        init: GuestInit::ScriptedPeer, forwarder_module: true, loopback_module: true, extra,
    }).expect("image");
    println!("# host kernel_release={} ch={}", kit.kernel_release, kit.cloud_hypervisor_bin.display());
    let mut guest = kit.boot_scripted_with(&image, overdrive_testing::guest_kit::cid_bands::INIT_IN_GUEST_LANE.raw(7), work.path(), &ScriptedBootExtra {
        memory_mib: Some(1024), vcpus: Some(2), ..Default::default()
    }).expect("boot L1");
    let code = guest.peer().exec(&["/usr/bin/nvprobe", "l1", "/lib/nv", "/l2/kernel", "/l2/rootfs.ext4", "/usr/bin/cloud-hypervisor"], Duration::from_secs(400));
    println!("# L1 exec result: {code:?}");
    println!("===== L1 console =====\n{}", guest.vm.console());
    let _ = guest.take_peer().power_off();
    let _ = guest.vm.wait_exit(Duration::from_secs(30));
}
