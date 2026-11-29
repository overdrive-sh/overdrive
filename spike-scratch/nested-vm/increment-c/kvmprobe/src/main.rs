//! Prints KVM_GET_API_VERSION and the result of KVM_CREATE_VM on /dev/kvm.
fn errno() -> i32 {
    std::io::Error::last_os_error().raw_os_error().unwrap_or(0)
}
fn main() {
    // SAFETY: plain syscalls on an fd we own.
    unsafe {
        let fd = libc::open(c"/dev/kvm".as_ptr(), libc::O_RDWR | libc::O_CLOEXEC);
        if fd < 0 {
            println!("kvmprobe: open(/dev/kvm) FAILED errno={}", errno());
            std::process::exit(2);
        }
        let api = libc::ioctl(fd, 0xAE00, 0usize);
        if api < 0 {
            println!("kvmprobe: KVM_GET_API_VERSION FAILED errno={}", errno());
        }
        println!("kvmprobe: KVM_GET_API_VERSION={api}");
        let vm = libc::ioctl(fd, 0xAE01, 0usize);
        if vm < 0 {
            println!("kvmprobe: KVM_CREATE_VM FAILED errno={}", errno());
            std::process::exit(3);
        }
        println!("kvmprobe: KVM_CREATE_VM ok vmfd={vm}");
    }
}
