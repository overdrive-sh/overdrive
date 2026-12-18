//! K-probe: raw-syscall check of Part 1(a). After write()/connect()/close() returns on a 127.0.0.1 TCP socket, is the
//! peer already readable (poll(fd, 0) timeout 0, no tokio, no epoll wait)?
//!
//! Hypothesis:        loopback xmit -> netif_rx backlog -> softirq runs inline in local_bh_enable before the syscall
//!                    returns, so the peer is readable/connected/RDHUP/ERR at return: 0 "not ready" in every case,
//!                    including under CPU contention pinned to one core, EXCEPT Nagle holding a 2nd small write.
//! Predicted outcome: notready=0 for connect/accept, write(nodelay), FIN, RST. Nagle case may show partial delivery.
//! Falsification:     any notready>0 on a case other than Nagle (a deferred-to-ksoftirqd delivery).
//!
//! usage: kprobe run [N] [pin_cpu|-]      kprobe flood <cpu|-> <threads> <secs>      kprobe burn <cpu|-> <threads> <secs>
use std::io::{Read, Write};
use std::mem::{size_of, zeroed};
use std::net::{TcpListener, TcpStream};
use std::time::{Duration, Instant};

fn pin(cpu: &str) {
    if cpu == "-" {
        return;
    }
    let c: usize = cpu.parse().unwrap();
    unsafe {
        let mut set: libc::cpu_set_t = zeroed();
        libc::CPU_SET(c, &mut set);
        let r = libc::sched_setaffinity(0, size_of::<libc::cpu_set_t>(), &set);
        assert_eq!(r, 0, "sched_setaffinity");
    }
}

fn sin(port: u16) -> libc::sockaddr_in {
    let mut a: libc::sockaddr_in = unsafe { zeroed() };
    a.sin_family = libc::AF_INET as u16;
    a.sin_port = port.to_be();
    a.sin_addr.s_addr = u32::from_ne_bytes([127, 0, 0, 1]);
    a
}

unsafe fn sock() -> i32 {
    libc::socket(libc::AF_INET, libc::SOCK_STREAM | libc::SOCK_NONBLOCK | libc::SOCK_CLOEXEC, 0)
}

unsafe fn listener() -> (i32, u16) {
    let l = sock();
    let a = sin(0);
    assert_eq!(libc::bind(l, &a as *const _ as *const libc::sockaddr, size_of::<libc::sockaddr_in>() as u32), 0);
    assert_eq!(libc::listen(l, 1024), 0);
    let mut b: libc::sockaddr_in = zeroed();
    let mut len = size_of::<libc::sockaddr_in>() as u32;
    assert_eq!(libc::getsockname(l, &mut b as *mut _ as *mut libc::sockaddr, &mut len), 0);
    (l, u16::from_be(b.sin_port))
}

fn poll0(fd: i32, ev: i16) -> i16 {
    let mut p = libc::pollfd { fd, events: ev, revents: 0 };
    unsafe { libc::poll(&mut p, 1, 0) };
    p.revents
}

fn fionread(fd: i32) -> i32 {
    let mut n: i32 = 0;
    unsafe { libc::ioctl(fd, libc::FIONREAD, &mut n) };
    n
}

fn nodelay(fd: i32, on: bool) {
    let v: i32 = on as i32;
    unsafe { libc::setsockopt(fd, libc::IPPROTO_TCP, libc::TCP_NODELAY, &v as *const _ as *const _, 4) };
}

/// Nonblocking connect; returns (client, connect_errno, client_writable_at_return, listener_readable_at_return).
unsafe fn connect_now(l: i32, port: u16) -> (i32, i32, bool, bool) {
    let c = sock();
    let a = sin(port);
    let r = libc::connect(c, &a as *const _ as *const libc::sockaddr, size_of::<libc::sockaddr_in>() as u32);
    let e = if r == 0 { 0 } else { *libc::__errno_location() };
    let out = poll0(c, libc::POLLOUT) & libc::POLLOUT != 0;
    let mut soerr: i32 = -1;
    let mut len = 4u32;
    libc::getsockopt(c, libc::SOL_SOCKET, libc::SO_ERROR, &mut soerr as *mut _ as *mut _, &mut len);
    let lin = poll0(l, libc::POLLIN) & libc::POLLIN != 0;
    (c, e, out && soerr == 0, lin)
}

unsafe fn accept_now(l: i32) -> i32 {
    libc::accept4(l, std::ptr::null_mut(), std::ptr::null_mut(), libc::SOCK_NONBLOCK | libc::SOCK_CLOEXEC)
}

/// A connected pair, waiting (bounded, counted) if the handshake was not complete at return.
unsafe fn pair(l: i32, port: u16, nd: bool, deferred: &mut u64) -> (i32, i32) {
    let (c, _, out, lin) = connect_now(l, port);
    if !(out && lin) {
        *deferred += 1;
    }
    let mut s = accept_now(l);
    let t0 = Instant::now();
    while s < 0 && t0.elapsed() < Duration::from_secs(2) {
        let mut p = libc::pollfd { fd: l, events: libc::POLLIN, revents: 0 };
        libc::poll(&mut p, 1, 1);
        s = accept_now(l);
    }
    assert!(s >= 0, "accept never succeeded");
    nodelay(c, nd);
    nodelay(s, nd);
    (c, s)
}

fn softnet() -> (u64, u64, u64) {
    // /proc/net/softnet_stat: per-cpu hex columns: processed dropped time_squeeze ...
    let t = std::fs::read_to_string("/proc/net/softnet_stat").unwrap_or_default();
    let (mut p, mut d, mut s) = (0, 0, 0);
    for l in t.lines() {
        let f: Vec<u64> = l.split_whitespace().map(|x| u64::from_str_radix(x, 16).unwrap_or(0)).collect();
        if f.len() > 2 {
            p += f[0];
            d += f[1];
            s += f[2];
        }
    }
    (p, d, s)
}

fn net_rx_softirqs() -> u64 {
    let t = std::fs::read_to_string("/proc/softirqs").unwrap_or_default();
    t.lines()
        .find(|l| l.trim_start().starts_with("NET_RX"))
        .map(|l| l.split_whitespace().skip(1).filter_map(|x| x.parse::<u64>().ok()).sum())
        .unwrap_or(0)
}

fn run(n: usize) {
    unsafe {
        let (l, port) = listener();
        let mut deferred = 0u64;
        let (sn0, rx0) = (softnet(), net_rx_softirqs());

        // K2: connect(): nonblocking connect() return state; accept immediately.
        let (mut not_est, mut not_lin, mut accept_eagain, mut conn_errno_ok) = (0, 0, 0, 0);
        for _ in 0..n {
            let (c, e, out, lin) = connect_now(l, port);
            if e == libc::EINPROGRESS || e == 0 {
                conn_errno_ok += 1;
            }
            if !out {
                not_est += 1;
            }
            if !lin {
                not_lin += 1;
            }
            let s = accept_now(l);
            if s < 0 {
                accept_eagain += 1;
                let mut p = libc::pollfd { fd: l, events: libc::POLLIN, revents: 0 };
                libc::poll(&mut p, 1, 100);
                let s2 = accept_now(l);
                if s2 >= 0 {
                    libc::close(s2);
                }
            } else {
                libc::close(s);
            }
            libc::close(c);
        }
        println!(
            "K2 connect()  n={n} errno_ok={conn_errno_ok} client_not_established_at_return={not_est} \
             listener_not_readable_at_return={not_lin} accept_EAGAIN_immediately={accept_eagain}"
        );

        // K1: write -> peer readable at return, various sizes, nodelay on/off, fresh connection reused n times.
        for &(size, nd) in &[(1usize, true), (1, false), (100, false), (1448, false), (65536, true), (65536, false)] {
            let (c, s) = pair(l, port, nd, &mut deferred);
            let buf = vec![b'x'; size];
            let mut sink = vec![0u8; 1 << 20];
            let (mut notready, mut short, mut partial_write) = (0u64, 0u64, 0u64);
            for _ in 0..n {
                let w = libc::write(c, buf.as_ptr() as *const _, size);
                if w < 0 || (w as usize) != size {
                    partial_write += 1;
                }
                let got = fionread(s) as isize;
                if poll0(s, libc::POLLIN) & libc::POLLIN == 0 {
                    notready += 1;
                }
                if w > 0 && got != w {
                    short += 1;
                }
                // drain
                loop {
                    let r = libc::read(s, sink.as_mut_ptr() as *mut _, sink.len());
                    if r <= 0 {
                        break;
                    }
                }
            }
            println!(
                "K1 write {size}B nodelay={nd}: n={n} peer_not_readable_at_return={notready} \
                 fionread_ne_written={short} partial_writes={partial_write}"
            );
            libc::close(c);
            libc::close(s);
        }

        // K1n: Nagle. Two back-to-back small writes on one connection, peer never reads in between, repeated on
        // the SAME connection so the quickack budget is exhausted. Is the 2nd byte readable at return?
        for nd in [false, true] {
            let (c, s) = pair(l, port, nd, &mut deferred);
            let mut sink = [0u8; 4096];
            let (mut held, mut rounds) = (0u64, 0u64);
            for _ in 0..(n / 4).max(1000) {
                libc::write(c, b"a".as_ptr() as *const _, 1);
                libc::write(c, b"b".as_ptr() as *const _, 1);
                rounds += 1;
                if fionread(s) != 2 {
                    held += 1;
                }
                // wait (bounded) for the rest so the next round starts clean
                let t0 = Instant::now();
                let mut have = 0isize;
                while have < 2 && t0.elapsed() < Duration::from_millis(400) {
                    let r = libc::read(s, sink.as_mut_ptr() as *mut _, sink.len());
                    if r > 0 {
                        have += r;
                    }
                }
            }
            println!("K1n two small writes, nodelay={nd}: rounds={rounds} second_byte_held_by_sender_at_return={held}");
            libc::close(c);
            libc::close(s);
        }

        // K3: FIN via close() / shutdown(WR).
        for how in ["close", "shutdown_wr"] {
            let (mut no_rdhup, mut no_eof) = (0u64, 0u64);
            for _ in 0..n {
                let (c, s) = pair(l, port, false, &mut deferred);
                if how == "close" {
                    libc::close(c);
                } else {
                    libc::shutdown(c, libc::SHUT_WR);
                }
                if poll0(s, libc::POLLRDHUP) & libc::POLLRDHUP == 0 {
                    no_rdhup += 1;
                }
                let mut b = [0u8; 8];
                if libc::read(s, b.as_mut_ptr() as *mut _, 8) != 0 {
                    no_eof += 1;
                }
                libc::close(s);
                if how != "close" {
                    libc::close(c);
                }
            }
            println!("K3 FIN via {how}: n={n} peer_no_RDHUP_at_return={no_rdhup} read_not_EOF_at_return={no_eof}");
        }

        // K4: RST via SO_LINGER{1,0} close; and RST because unread data at close.
        for how in ["linger0", "unread_data"] {
            let (mut no_err, mut no_reset) = (0u64, 0u64);
            for _ in 0..n {
                let (c, s) = pair(l, port, true, &mut deferred);
                if how == "linger0" {
                    let lg = libc::linger { l_onoff: 1, l_linger: 0 };
                    libc::setsockopt(c, libc::SOL_SOCKET, libc::SO_LINGER, &lg as *const _ as *const _, 8);
                    libc::close(c);
                } else {
                    // peer sends a byte that this side never reads, then closes: close() emits RST.
                    libc::write(s, b"z".as_ptr() as *const _, 1);
                    libc::close(c);
                }
                let rev = poll0(s, libc::POLLIN);
                if rev & (libc::POLLERR | libc::POLLHUP) == 0 {
                    no_err += 1;
                }
                let mut b = [0u8; 8];
                let r = libc::read(s, b.as_mut_ptr() as *mut _, 8);
                let e = *libc::__errno_location();
                if !(r < 0 && e == libc::ECONNRESET) {
                    no_reset += 1;
                }
                libc::close(s);
            }
            println!("K4 RST via {how}: n={n} no_ERR_or_HUP_at_return={no_err} read_not_ECONNRESET_at_return={no_reset}");
        }
        println!("handshake_incomplete_at_return_in_pair()={deferred}");
        let (sn1, rx1) = (softnet(), net_rx_softirqs());
        println!(
            "softnet delta: processed={} dropped={} time_squeeze={}  NET_RX softirqs delta={}",
            sn1.0 - sn0.0,
            sn1.1 - sn0.1,
            sn1.2 - sn0.2,
            rx1 - rx0
        );
    }
}

fn flood(threads: usize, secs: u64) {
    let end = Instant::now() + Duration::from_secs(secs);
    let mut hs = vec![];
    for _ in 0..threads {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = l.local_addr().unwrap();
        let mut c = TcpStream::connect(addr).unwrap();
        let (mut s, _) = l.accept().unwrap();
        c.set_nodelay(true).unwrap();
        s.set_read_timeout(Some(Duration::from_millis(100))).unwrap();
        hs.push(std::thread::spawn(move || {
            let buf = [0u8; 1448];
            while Instant::now() < end {
                if c.write_all(&buf[..64]).is_err() {
                    break;
                }
            }
        }));
        hs.push(std::thread::spawn(move || {
            let mut b = [0u8; 65536];
            while Instant::now() < end {
                let _ = s.read(&mut b);
            }
        }));
    }
    for h in hs {
        let _ = h.join();
    }
}

fn burn(threads: usize, secs: u64) {
    let end = Instant::now() + Duration::from_secs(secs);
    let hs: Vec<_> = (0..threads)
        .map(|_| {
            std::thread::spawn(move || {
                let mut x = 1u64;
                while Instant::now() < end {
                    for _ in 0..10_000 {
                        x = x.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
                    }
                    std::hint::black_box(x);
                }
            })
        })
        .collect();
    for h in hs {
        let _ = h.join();
    }
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    match a.get(1).map(String::as_str) {
        Some("run") => {
            let n = a.get(2).and_then(|x| x.parse().ok()).unwrap_or(20_000);
            pin(a.get(3).map_or("-", String::as_str));
            run(n)
        }
        Some("flood") => {
            pin(&a[2]);
            flood(a[3].parse().unwrap(), a[4].parse().unwrap())
        }
        Some("burn") => {
            pin(&a[2]);
            burn(a[3].parse().unwrap(), a[4].parse().unwrap())
        }
        _ => eprintln!("usage: kprobe run [N] [cpu|-] | flood <cpu|-> <threads> <secs> | burn <cpu|-> <threads> <secs>"),
    }
}
