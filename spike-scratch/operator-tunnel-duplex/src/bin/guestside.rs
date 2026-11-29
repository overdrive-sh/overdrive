//! In-guest program (the guest application). Runs as the operator command of a production-init
//! guest. Connects to the host over vsock (CID 2) and plays one scenario.
//!   bulk  <port> <bytes>                 : send <bytes> and receive <bytes> concurrently
//!   early <port> <head> <reply> <hold_s> : read <head> bytes, write <reply> bytes, then STOP reading
#[path = "../stream.rs"]
mod stream;
use sha2::{Digest, Sha256};
use std::fs::File;
use std::io::{Read, Write};
use std::os::fd::FromRawFd;
use std::time::{Duration, Instant};
use stream::*;

fn connect(port: u32) -> File {
    unsafe {
        let fd = libc::socket(libc::AF_VSOCK, libc::SOCK_STREAM | libc::SOCK_CLOEXEC, 0);
        assert!(fd >= 0, "socket: {}", std::io::Error::last_os_error());
        let mut a: libc::sockaddr_vm = std::mem::zeroed();
        a.svm_family = libc::AF_VSOCK as _;
        a.svm_cid = 2;
        a.svm_port = port;
        let mut last = None;
        for _ in 0..50 {
            let r = libc::connect(fd, (&raw const a).cast(), size_of::<libc::sockaddr_vm>() as u32);
            if r == 0 {
                return File::from_raw_fd(fd);
            }
            last = Some(std::io::Error::last_os_error());
            std::thread::sleep(Duration::from_millis(100));
        }
        panic!("connect: {:?}", last);
    }
}

fn write_stream(mut f: File, seed: u64, n: u64) -> (String, Instant) {
    let mut g = Gen::new(seed);
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    let mut left = n;
    while left > 0 {
        let k = left.min(buf.len() as u64) as usize;
        g.fill(&mut buf[..k]);
        h.update(&buf[..k]);
        f.write_all(&buf[..k]).expect("guest write");
        left -= k as u64;
    }
    (hex(&h.finalize()), Instant::now())
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let port: u32 = a[2].parse().unwrap();
    let t0 = Instant::now();
    let mut conn = connect(port);
    println!("GUEST connected mode={} t={:?}", a[1], t0.elapsed());
    match a[1].as_str() {
        "bulk" => {
            let n: u64 = a[3].parse().unwrap();
            let wf = conn.try_clone().unwrap();
            let fd = std::os::fd::AsRawFd::as_raw_fd(&wf);
            let w = std::thread::spawn(move || {
                let r = write_stream(wf, SEED_GUEST_TO_CLIENT, n);
                unsafe { libc::shutdown(fd, libc::SHUT_WR) };
                r
            });
            let mut h = Sha256::new();
            let mut buf = vec![0u8; 64 * 1024];
            let mut got = 0u64;
            let s = Instant::now();
            while got < n {
                let k = conn.read(&mut buf).expect("guest read");
                if k == 0 {
                    break;
                }
                h.update(&buf[..k]);
                got += k as u64;
            }
            let rx_secs = s.elapsed().as_secs_f64();
            let (txh, _) = w.join().unwrap();
            println!("GUEST_RESULT rx_bytes={got} rx_sha256={} tx_sha256={txh} rx_secs={rx_secs:.3}", hex(&h.finalize()));
        }
        "early" => {
            let head: usize = a[3].parse().unwrap();
            let reply: u64 = a[4].parse().unwrap();
            let hold: u64 = a[5].parse().unwrap();
            let mut hb = vec![0u8; head];
            conn.read_exact(&mut hb).expect("head");
            println!("GUEST head_read={head} t={:?}", t0.elapsed());
            let wf = conn.try_clone().unwrap();
            std::thread::spawn(move || {
                let (h, at) = write_stream(wf, SEED_GUEST_TO_CLIENT, reply);
                println!("GUEST reply_written={reply} sha256={h} t={:?}", at.duration_since(t0));
            });
            // Stop reading: the early-responder shape.
            std::thread::sleep(Duration::from_secs(hold));
            println!("GUEST exiting t={:?}", t0.elapsed());
        }
        m => panic!("unknown mode {m}"),
    }
}
