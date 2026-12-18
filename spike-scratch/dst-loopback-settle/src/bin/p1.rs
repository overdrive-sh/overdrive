//! P1: real loopback TCP sockets on a paused-clock `current_thread` runtime (enable_all + start_paused), with the
//! harness settle (`sleep(1ns)`). Counts how often a tokio timer beats an already-delivered peer action.
//!
//! Hypothesis:        a peer action taken synchronously in-runtime (write / FIN / RST / connect) is delivered to the
//!                    receiving socket before the syscall returns (Part 1a), tokio polls epoll with timeout 0 before it
//!                    advances the paused clock (Part 1b), so a read raced against a deadline D > one settle (1 ms)
//!                    always yields the data; for D == 1 ms (the settle granularity) the data and the timer become ready in the SAME
//!                    park, and the verdict depends on how the race is written (timeout() value-first: data;
//!                    biased timer-first select!: timer; unbiased select!: seed-dependent coin flip).
//!                    The observer woken by the settle timer runs BEFORE the task the same epoll turn woke, so ONE
//!                    settle leaves the I/O-woken task un-run (stale); two settles do not.
//! Predicted outcome: D>=2ms: data=N timer=0 for every mode. D=1ms: timeout() data=N; timer-first select! timer=N;
//!                    unbiased select! mixed (stable build) / reproducible per rng_seed (unstable). settle=1 -> stale=N,
//!                    settle=2 -> stale=0. Thread-write control (peer not in the runtime): timer wins for small D.
//!                    Nagle: 2nd small write may be held by the kernel (K1n) -> read_exact(2) hits the timer.
//! Falsification:     timer>0 for D>=2ms with an in-runtime peer; or stale>0 after 2 settles.
//!
//! usage: p1 <scenario> <N>      scenarios: s1 s2 s3 s4 s5 all
use std::collections::BTreeMap;
use std::io::{ErrorKind, Write as _};
use std::time::Duration;

use tokio::io::AsyncReadExt;
use tokio::net::{TcpListener, TcpStream};
use tokio::time::{sleep, timeout};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    Timeout,
    SelectUnbiased,
    SelectTimerFirst,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Out {
    Data,
    Eof,
    Reset,
    Timer,
    Err,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stim {
    Write,
    Fin,
    Rst,
    /// The peer is an OS thread outside the runtime: writes after `us` real microseconds.
    ThreadWrite(u64),
}

fn rt(i: u64) -> tokio::runtime::Runtime {
    let mut b = tokio::runtime::Builder::new_current_thread();
    b.enable_all().start_paused(true);
    #[cfg(tokio_unstable)]
    b.rng_seed(tokio::runtime::RngSeed::from_bytes(&i.to_le_bytes()));
    let _ = i;
    b.build().unwrap()
}

/// Close with RST instead of FIN so the probe does not pile up TIME_WAIT 4-tuples (the ephemeral range is ~28k; one
/// run opens >100k connections). The FIN/RST stimuli themselves are real FIN/RST.
fn rst(s: &TcpStream) {
    let _ = s.set_linger(Some(Duration::ZERO));
}

fn rst_std(s: &std::net::TcpStream) {
    use std::os::fd::AsRawFd;
    let lg = libc::linger { l_onoff: 1, l_linger: 0 };
    unsafe { libc::setsockopt(s.as_raw_fd(), libc::SOL_SOCKET, libc::SO_LINGER, &lg as *const _ as *const _, 8) };
}

fn classify(r: std::io::Result<usize>) -> Out {
    match r {
        Ok(0) => Out::Eof,
        Ok(_) => Out::Data,
        Err(e) if e.kind() == ErrorKind::ConnectionReset => Out::Reset,
        Err(_) => Out::Err,
    }
}

async fn race(mode: Mode, d: Duration, s: &mut TcpStream) -> Out {
    let out = race_inner(mode, d, s).await;
    rst(s);
    out
}

async fn race_inner(mode: Mode, d: Duration, s: &mut TcpStream) -> Out {
    let mut b = [0u8; 16];
    match mode {
        Mode::Timeout => match timeout(d, s.read(&mut b)).await {
            Ok(r) => classify(r),
            Err(_) => Out::Timer,
        },
        Mode::SelectUnbiased => tokio::select! {
            r = s.read(&mut b) => classify(r),
            () = sleep(d) => Out::Timer,
        },
        Mode::SelectTimerFirst => tokio::select! {
            biased;
            () = sleep(d) => Out::Timer,
            r = s.read(&mut b) => classify(r),
        },
    }
}

/// One iteration. Returns (outcome at the observation point if the task had finished, eventual outcome).
fn s1_once(i: u64, mode: Mode, d: Duration, stim: Stim, settles: u32) -> (Option<Out>, Out) {
    rt(i).block_on(async move {
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = l.local_addr().unwrap();
        let c = TcpStream::connect(addr).await.unwrap();
        let (mut s, _) = l.accept().await.unwrap();
        let mut h = tokio::spawn(async move { race(mode, d, &mut s).await });
        let mut keep = None;
        let mut jh = None;
        match stim {
            Stim::Write => {
                c.try_write(b"x").unwrap();
                keep = Some(c);
            }
            Stim::Fin => drop(c),
            Stim::Rst => {
                c.set_linger(Some(Duration::ZERO)).unwrap();
                drop(c)
            }
            Stim::ThreadWrite(us) => {
                let mut std = c.into_std().unwrap();
                std.set_nonblocking(false).unwrap();
                jh = Some(std::thread::spawn(move || {
                    std::thread::sleep(Duration::from_micros(us));
                    let _ = std.write_all(b"x");
                    std
                }));
            }
        }
        if settles == 0 {
            tokio::task::yield_now().await;
        } else {
            for _ in 0..settles {
                sleep(Duration::from_nanos(1)).await;
            }
        }
        let at_obs = if h.is_finished() { Some((&mut h).await.unwrap()) } else { None };
        let res = match at_obs {
            Some(o) => (Some(o), o),
            None => (None, h.await.unwrap()),
        };
        if let Some(k) = &keep {
            rst(k);
        }
        drop(keep);
        if let Some(j) = jh {
            if let Ok(st) = j.join() {
                rst_std(&st);
            }
        }
        res
    })
}

fn hist(label: &str, n: u64, results: &[(Option<Out>, Out)]) {
    let mut eventual: BTreeMap<Out, u64> = BTreeMap::new();
    let mut stale = 0u64;
    for (obs, ev) in results {
        *eventual.entry(*ev).or_default() += 1;
        if obs.is_none() {
            stale += 1;
        }
    }
    let g = |o| eventual.get(&o).copied().unwrap_or(0);
    println!(
        "{label:<58} N={n} data={} eof={} reset={} timer={} err={} | observer_saw_task_unfinished(stale)={stale}",
        g(Out::Data),
        g(Out::Eof),
        g(Out::Reset),
        g(Out::Timer),
        g(Out::Err)
    );
}

fn s1(n: u64) {
    println!("--- S1: peer action in-runtime, reader raced against deadline D (fresh runtime per iteration)");
    let ds = [1u64, 2, 5, 100, 1000];
    for stim in [Stim::Write, Stim::Fin, Stim::Rst] {
        for mode in [Mode::Timeout, Mode::SelectUnbiased, Mode::SelectTimerFirst] {
            for &d in &ds {
                for settles in [1u32, 2] {
                    let r: Vec<_> =
                        (0..n).map(|i| s1_once(i, mode, Duration::from_millis(d), stim, settles)).collect();
                    hist(&format!("{stim:?} {mode:?} D={d}ms settles={settles}"), n, &r);
                }
            }
        }
    }
    println!("--- S1 control C1: no settle (single yield_now) instead of the settle");
    for mode in [Mode::Timeout, Mode::SelectUnbiased] {
        for &d in &[1u64, 100] {
            let r: Vec<_> =
                (0..n).map(|i| s1_once(i, mode, Duration::from_millis(d), Stim::Write, 0)).collect();
            hist(&format!("Write {mode:?} D={d}ms settles=0 (yield only)"), n, &r);
        }
    }
    println!("--- S1 control C2: peer is an OS thread outside the runtime (writes after 200us real time), settles=1/2");
    for mode in [Mode::Timeout, Mode::SelectUnbiased] {
        for &d in &[1u64, 5, 100, 1000] {
            for settles in [1u32, 2] {
                let r: Vec<_> = (0..n)
                    .map(|i| s1_once(i, mode, Duration::from_millis(d), Stim::ThreadWrite(200), settles))
                    .collect();
                hist(&format!("ThreadWrite(200us) {mode:?} D={d}ms settles={settles}"), n, &r);
            }
        }
    }
}

/// S2: handshake. Returns (outcome, stale).
/// S7: twin check of the D == settle-granularity tie. Each seed runs twice in two fresh runtimes; count seeds whose
/// two outcomes differ. Stable tokio: the unbiased select! start branch is thread_rng (OS-seeded), so ~50% differ.
/// With tokio_unstable + rng_seed(seed): 0.
fn s7(n: u64) {
    println!("--- S7: twin runs (same seed, two fresh runtimes) of the 1 ms tie, unbiased select!, Write stimulus, settles=2");
    let mismatches = (0..n)
        .filter(|&i| {
            let a = s1_once(i, Mode::SelectUnbiased, Duration::from_millis(1), Stim::Write, 2).1;
            let b = s1_once(i, Mode::SelectUnbiased, Duration::from_millis(1), Stim::Write, 2).1;
            a != b
        })
        .count();
    println!("S7 twin_mismatches={mismatches}/{n} (cfg tokio_unstable={})", cfg!(tokio_unstable));
}

fn s2a_once(i: u64, d: Duration, settles: u32) -> (bool, bool) {
    rt(i).block_on(async move {
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = l.local_addr().unwrap();
        let h = tokio::spawn(async move {
            match timeout(d, l.accept()).await {
                Ok(Ok((st, _))) => {
                    rst(&st);
                    true
                }
                _ => false,
            }
        });
        sleep(Duration::from_nanos(1)).await; // acceptor parked on its read-interest
        let _c = std::net::TcpStream::connect(addr).unwrap();
        rst_std(&_c); // blocking connect: handshake done in-kernel at return
        for _ in 0..settles {
            sleep(Duration::from_nanos(1)).await;
        }
        let stale = !h.is_finished();
        (h.await.unwrap(), stale)
    })
}

fn s2b_once(i: u64, d: Duration, settles: u32) -> (bool, bool, bool) {
    rt(i).block_on(async move {
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = l.local_addr().unwrap();
        // Both ends are returned and closed (RST) only after the observation, so the close cannot reach the peer
        // while the connect task is still deciding.
        let acc = tokio::spawn(async move { l.accept().await.ok().map(|(st, _)| st) });
        let mut h = tokio::spawn(async move {
            tokio::select! {
                r = TcpStream::connect(addr) => r.ok(),
                () = sleep(d) => None,
            }
        });
        for _ in 0..settles {
            sleep(Duration::from_nanos(1)).await;
        }
        let stale = !h.is_finished();
        let c = (&mut h).await.unwrap();
        let a = acc.await.unwrap();
        let res = (c.is_some(), a.is_some(), stale);
        if let Some(c) = &c {
            rst(c);
        }
        if let Some(a) = &a {
            rst(a);
        }
        res
    })
}

fn s2(n: u64) {
    println!("--- S2a: blocking std connect() in-runtime vs acceptor `timeout(D, accept())`");
    for &d in &[1u64, 2, 100, 1000] {
        for settles in [1u32, 2] {
            let r: Vec<_> = (0..n).map(|i| s2a_once(i, Duration::from_millis(d), settles)).collect();
            let ok = r.iter().filter(|x| x.0).count();
            let stale = r.iter().filter(|x| x.1).count();
            println!("S2a D={d}ms settles={settles:<2} N={n} accepted={ok} timer_won={} stale={stale}", n as usize - ok);
        }
    }
    println!("--- S2b: tokio async connect raced by `select!{{connect, sleep(D)}}` (the connector shape, tokio timer)");
    for &d in &[1u64, 2, 100, 1000] {
        for settles in [1u32, 2] {
            let r: Vec<_> = (0..n).map(|i| s2b_once(i, Duration::from_millis(d), settles)).collect();
            let ok = r.iter().filter(|x| x.0).count();
            let acc = r.iter().filter(|x| x.1).count();
            let stale = r.iter().filter(|x| x.2).count();
            println!(
                "S2b D={d}ms settles={settles:<2} N={n} connected={ok} timer_won={} accepted={acc} stale={stale}",
                n as usize - ok
            );
        }
    }
}

/// S4: Nagle / delayed-ACK. R rounds on ONE connection: two back-to-back 1-byte try_writes, then
/// `timeout(D, read_exact(2))`. A kernel-held second byte is released by a real-time kernel timer that a paused
/// virtual clock cannot wait for.
fn s4_once(i: u64, d: Duration, nodelay: bool, rounds: u32) -> (u32, u32) {
    rt(i).block_on(async move {
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = l.local_addr().unwrap();
        let c = TcpStream::connect(addr).await.unwrap();
        let (mut s, _) = l.accept().await.unwrap();
        c.set_nodelay(nodelay).unwrap();
        s.set_nodelay(nodelay).unwrap();
        let (mut timer, mut partial) = (0, 0);
        for _ in 0..rounds {
            c.try_write(b"a").unwrap();
            c.try_write(b"b").unwrap();
            let mut b = [0u8; 2];
            match timeout(d, s.read_exact(&mut b)).await {
                Ok(Ok(_)) => {}
                Ok(Err(_)) => partial += 1,
                Err(_) => timer += 1,
            }
            // clear anything left so the next round starts clean (bounded by a real-time-free virtual 5 s)
            let mut sink = [0u8; 16];
            while let Ok(Ok(k)) = timeout(Duration::from_millis(1), s.read(&mut sink)).await {
                if k == 0 {
                    break;
                }
            }
        }
        rst(&c);
        rst(&s);
        (timer, partial)
    })
}

fn s4(n: u64) {
    println!("--- S4: two back-to-back 1-byte writes on one connection, read_exact(2) raced by timeout(D); rounds=200 per runtime");
    let runs = (n / 200).max(5);
    for nodelay in [true, false] {
        for &d in &[1u64, 50, 1000] {
            let mut timer = 0u64;
            let mut partial = 0u64;
            for i in 0..runs {
                let (t, p) = s4_once(i, Duration::from_millis(d), nodelay, 200);
                timer += u64::from(t);
                partial += u64::from(p);
            }
            println!(
                "S4 nodelay={nodelay:<5} D={d}ms rounds={} timer_won={timer} partial/err={partial}",
                runs * 200
            );
        }
    }
}

/// S5: the harness's own builder (`enable_time().start_paused(true)`, no `enable_io`) cannot host a socket.
fn s5() {
    println!("--- S5: harness paused_runtime builder (enable_time only) hosting a tokio TcpListener");
    let mut b = tokio::runtime::Builder::new_current_thread();
    b.enable_time().start_paused(true);
    let r = b.build().unwrap();
    let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        r.block_on(async { TcpListener::bind("127.0.0.1:0").await.map(|_| ()) })
    }));
    match res {
        Ok(v) => println!("S5 enable_time only: bind returned {v:?}"),
        Err(e) => println!(
            "S5 enable_time only: PANIC {:?}",
            e.downcast_ref::<String>().cloned().or_else(|| e.downcast_ref::<&str>().map(|s| (*s).to_owned()))
        ),
    }
    let r = tokio::runtime::Builder::new_current_thread().enable_all().start_paused(true).build().unwrap();
    let v = r.block_on(async { TcpListener::bind("127.0.0.1:0").await.map(|_| ()) });
    println!("S5 enable_all: bind returned {v:?}");
}

fn pin_from_env() {
    if let Ok(c) = std::env::var("PIN_CPU") {
        let c: usize = c.parse().unwrap();
        unsafe {
            let mut set: libc::cpu_set_t = std::mem::zeroed();
            libc::CPU_SET(c, &mut set);
            assert_eq!(libc::sched_setaffinity(0, std::mem::size_of::<libc::cpu_set_t>(), &set), 0);
        }
        println!("pinned to cpu {c}");
    }
}

/// S6: does the paused clock advance to the next timer in the park that also delivers an epoll readiness?
/// Data is written BEFORE the reader first polls. Reports the virtual time the reader finished at, and the outcome.
/// shape a: reader is the block_on future itself; shape b: reader is a spawned task and main awaits its JoinHandle;
/// shape c: reader is spawned, main holds a 1 ms-earlier timer (the settle).
fn s6() {
    println!("--- S6: virtual time at completion of a read whose data was written before the first poll");
    for shape in ["a:block_on-future", "b:spawned+join", "c:spawned+settle"] {
        for &d in &[1u64, 50, 1000] {
            let (out, el) = rt(1).block_on(async move {
                let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
                let addr = l.local_addr().unwrap();
                let c = TcpStream::connect(addr).await.unwrap();
                let (mut s, _) = l.accept().await.unwrap();
                c.try_write(b"x").unwrap();
                let t0 = tokio::time::Instant::now();
                let d = Duration::from_millis(d);
                let out = match shape.as_bytes()[0] {
                    b'a' => race(Mode::SelectTimerFirst, d, &mut s).await,
                    b'b' => tokio::spawn(async move { race(Mode::SelectTimerFirst, d, &mut s).await }).await.unwrap(),
                    _ => {
                        let h = tokio::spawn(async move { race(Mode::SelectTimerFirst, d, &mut s).await });
                        sleep(Duration::from_nanos(1)).await;
                        sleep(Duration::from_nanos(1)).await;
                        h.await.unwrap()
                    }
                };
                drop(c);
                (out, t0.elapsed())
            });
            println!("S6 {shape:<20} D={d:<5}ms (biased timer-first select) outcome={out:?} virtual_elapsed={el:?}");
        }
    }
}

fn main() {
    pin_from_env();
    let a: Vec<String> = std::env::args().collect();
    let sc = a.get(1).map_or("all", String::as_str);
    let n: u64 = a.get(2).and_then(|x| x.parse().ok()).unwrap_or(1000);
    println!("build: cfg(tokio_unstable)={} N={n} scenario={sc}", cfg!(tokio_unstable));
    if matches!(sc, "s5" | "all") {
        s5();
    }
    if matches!(sc, "s7" | "all") {
        s7(n);
    }
    if matches!(sc, "s6" | "all") {
        s6();
    }
    if matches!(sc, "s1" | "all") {
        s1(n);
    }
    if matches!(sc, "s2" | "all") {
        s2(n);
    }
    if matches!(sc, "s4" | "all") {
        s4(n);
    }
}
