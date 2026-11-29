//! Modes: `cpuid` (print the two bits + sysfs params), `l1 <modules-dir> <kernel> <rootfs> <ch>`
//! (the whole in-L1 experiment), or PID 1 (the L2 init: print cpu flags, power off).
use std::ffi::CString;
use std::fs;
use std::io::Write;
use std::os::fd::AsRawFd;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Entry {
    function: u32, index: u32, flags: u32, eax: u32, ebx: u32, ecx: u32, edx: u32, pad: [u32; 3],
}
#[repr(C)]
struct Cpuid2 { nent: u32, padding: u32, entries: [Entry; 256] }

const KVM_GET_SUPPORTED_CPUID: u32 = 0xC008_AE05;

fn say(s: &str) {
    println!("{s}");
    let _ = std::io::stdout().flush();
}

fn param(m: &str) -> String {
    fs::read_to_string(format!("/sys/module/{m}/parameters/nested"))
        .map(|s| s.trim().to_owned())
        .unwrap_or_else(|e| format!("<{e}>"))
}

fn cpuid_report(tag: &str) {
    say(&format!("[{tag}] uname -r = {}", uname()));
    say(&format!("[{tag}] sysfs kvm_amd.nested = {}", param("kvm_amd")));
    say(&format!("[{tag}] sysfs kvm_intel.nested = {}", param("kvm_intel")));
    let f = match fs::OpenOptions::new().read(true).write(true).open("/dev/kvm") {
        Ok(f) => f,
        Err(e) => { say(&format!("[{tag}] open /dev/kvm failed: {e}")); return; }
    };
    let mut b = Box::new(Cpuid2 { nent: 256, padding: 0, entries: [Entry::default(); 256] });
    let r = unsafe { libc::ioctl(f.as_raw_fd(), KVM_GET_SUPPORTED_CPUID as _, &mut *b as *mut Cpuid2) };
    if r < 0 {
        say(&format!("[{tag}] KVM_GET_SUPPORTED_CPUID failed: {}", std::io::Error::last_os_error()));
        return;
    }
    let (mut vmx, mut svm) = (None, None);
    for e in &b.entries[..b.nent as usize] {
        if e.function == 1 { vmx = Some((e.ecx >> 5) & 1); say(&format!("[{tag}] leaf 0x1 ecx = {:#010x}", e.ecx)); }
        if e.function == 0x8000_0001 { svm = Some((e.ecx >> 2) & 1); say(&format!("[{tag}] leaf 0x80000001 ecx = {:#010x}", e.ecx)); }
    }
    say(&format!("[{tag}] KVM_GET_SUPPORTED_CPUID nent={} VMX(1:ECX[5])={vmx:?} SVM(0x80000001:ECX[2])={svm:?}", b.nent));
}

fn uname() -> String {
    let mut u: libc::utsname = unsafe { std::mem::zeroed() };
    unsafe { libc::uname(&mut u) };
    unsafe { std::ffi::CStr::from_ptr(u.release.as_ptr()) }.to_string_lossy().into_owned()
}

fn insmod(path: &str, args: &str) -> String {
    let f = match fs::File::open(path) { Ok(f) => f, Err(e) => return format!("open {path}: {e}") };
    let a = CString::new(args).unwrap();
    let r = unsafe { libc::syscall(libc::SYS_finit_module, f.as_raw_fd(), a.as_ptr(), 0) };
    if r == 0 { format!("insmod {path} '{args}' ok") } else { format!("insmod {path} '{args}': {}", std::io::Error::last_os_error()) }
}
fn rmmod(name: &str) -> String {
    let n = CString::new(name).unwrap();
    let r = unsafe { libc::syscall(libc::SYS_delete_module, n.as_ptr(), libc::O_NONBLOCK) };
    if r == 0 { format!("rmmod {name} ok") } else { format!("rmmod {name}: {}", std::io::Error::last_os_error()) }
}

fn l2(tag: &str, ch: &str, kernel: &str, rootfs: &str, cpus: &str) {
    let log = format!("/tmp/l2-{tag}.log");
    let _ = fs::remove_file(&log);
    say(&format!("[{tag}] launching L2: {ch} --cpus {cpus}"));
    let mut child = match Command::new(ch)
        .args(["--kernel", kernel, "--disk", &format!("path={rootfs},image_type=raw"), "--cpus", cpus,
               "--memory", "size=128M", "--serial", &format!("file={log}"), "--console", "off",
               "--cmdline", "console=ttyS0 panic=1 root=/dev/vda rw init=/init"])
        .stdout(Stdio::piped()).stderr(Stdio::piped()).spawn()
    { Ok(c) => c, Err(e) => { say(&format!("[{tag}] spawn CH failed: {e}")); return; } };
    let t0 = Instant::now();
    let status = loop {
        if let Some(s) = child.try_wait().unwrap() { break Some(s); }
        if t0.elapsed() > Duration::from_secs(60) { let _ = child.kill(); let _ = child.wait(); break None; }
        std::thread::sleep(Duration::from_millis(200));
    };
    let out = child.wait_with_output().ok();
    say(&format!("[{tag}] CH exit after {:?}: {status:?}", t0.elapsed()));
    if let Some(o) = out {
        say(&format!("[{tag}] CH stdout: {}", String::from_utf8_lossy(&o.stdout)));
        say(&format!("[{tag}] CH stderr: {}", String::from_utf8_lossy(&o.stderr)));
    }
    say(&format!("[{tag}] L2 serial log:\n{}", fs::read_to_string(&log).unwrap_or_else(|e| format!("<{e}>"))));
}

fn l1(dir: &str, kernel: &str, rootfs: &str, ch: &str) {
    say(&format!("== L1 start; uname -r = {}", uname()));
    for nested in ["1", "0"] {
        say(&format!("===== kvm_amd nested={nested} ====="));
        for (m, a) in [("irqbypass", ""), ("ccp", ""), ("kvm", ""), ("kvm-amd", &format!("nested={nested}") as &str)] {
            say(&insmod(&format!("{dir}/{m}.ko"), a));
        }
        cpuid_report(&format!("L1 n={nested}"));
        l2(&format!("n{nested}-on"), ch, kernel, rootfs, "boot=1,nested=on");
        if nested == "1" {
            l2(&format!("n{nested}-off"), ch, kernel, rootfs, "boot=1");
        }
        say(&rmmod("kvm_amd"));
        say(&rmmod("kvm"));
    }
    say("== L1 done");
}

fn l2_init() {
    unsafe {
        let _ = libc::mkdir(c"/dev".as_ptr(), 0o755);
        let _ = libc::mkdir(c"/proc".as_ptr(), 0o755);
        libc::mount(c"devtmpfs".as_ptr(), c"/dev".as_ptr(), c"devtmpfs".as_ptr(), 0, std::ptr::null());
        libc::mount(c"proc".as_ptr(), c"/proc".as_ptr(), c"proc".as_ptr(), 0, std::ptr::null());
    }
    if let Ok(f) = fs::OpenOptions::new().write(true).open("/dev/ttyS0") {
        let fd = f.as_raw_fd();
        unsafe { libc::dup2(fd, 1); libc::dup2(fd, 2); }
    }
    let cpuinfo = fs::read_to_string("/proc/cpuinfo").unwrap_or_default();
    let flags = cpuinfo.lines().find(|l| l.starts_with("flags")).unwrap_or("");
    let has = |w: &str| flags.split_whitespace().any(|f| f == w);
    say(&format!("L2-GUEST uname -r = {}", uname()));
    say(&format!("L2-GUEST has svm={} vmx={} hypervisor={}", has("svm"), has("vmx"), has("hypervisor")));
    say(&format!("L2-GUEST /dev/kvm exists={}", std::path::Path::new("/dev/kvm").exists()));
    unsafe { libc::sync(); libc::reboot(libc::LINUX_REBOOT_CMD_POWER_OFF); }
}

fn main() {
    if unsafe { libc::getpid() } == 1 { return l2_init(); }
    let a: Vec<String> = std::env::args().collect();
    match a.get(1).map(String::as_str) {
        Some("cpuid") => cpuid_report("host"),
        Some("l1") => l1(&a[2], &a[3], &a[4], &a[5]),
        _ => eprintln!("usage"),
    }
}
