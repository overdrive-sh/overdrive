use redb::backends::FileBackend;
use redb::{Builder, Database, ReadableTable, StorageBackend, TableDefinition};
use std::fs::OpenOptions;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicI64, AtomicU32, Ordering::SeqCst};
use std::sync::Arc;
use std::time::Instant;

const T: TableDefinition<(&str, u32), &[u8]> = TableDefinition::new("journal");
const WF: &str = "wf-1";

// Failure kinds
const NONE: u32 = 0;
const WRITE: u32 = 1;
const SYNC: u32 = 2;
const PARTIAL: u32 = 3;
const SETLEN: u32 = 4;
const READ: u32 = 5;

#[derive(Default, Debug)]
struct Ctl {
    mode: AtomicU32,
    countdown: AtomicI64,
    triggered: AtomicU32,
}
impl Ctl {
    fn arm(&self, mode: u32, k: i64) {
        self.triggered.store(0, SeqCst);
        self.countdown.store(k, SeqCst);
        self.mode.store(mode, SeqCst);
    }
    // Fails exactly once (the k-th matching op), then storage is healthy again ("transient").
    fn hit(&self, kind: u32) -> bool {
        if self.mode.load(SeqCst) == kind {
            if self.countdown.fetch_sub(1, SeqCst) == 0 {
                self.mode.store(NONE, SeqCst);
                self.triggered.fetch_add(1, SeqCst);
                return true;
            }
        }
        false
    }
}

#[derive(Debug)]
struct FailBackend {
    inner: FileBackend,
    ctl: Arc<Ctl>,
}
impl FailBackend {
    fn open(path: &Path, ctl: Arc<Ctl>) -> Result<Self, redb::DatabaseError> {
        let f = OpenOptions::new().read(true).write(true).create(true).truncate(false).open(path)?;
        Ok(Self { inner: FileBackend::new(f)?, ctl })
    }
}
fn eio() -> io::Error {
    io::Error::new(io::ErrorKind::Other, "injected EIO")
}
impl StorageBackend for FailBackend {
    fn len(&self) -> Result<u64, io::Error> {
        self.inner.len()
    }
    fn read(&self, o: u64, l: usize) -> Result<Vec<u8>, io::Error> {
        if self.ctl.hit(READ) {
            return Err(eio());
        }
        self.inner.read(o, l)
    }
    fn set_len(&self, l: u64) -> Result<(), io::Error> {
        if self.ctl.hit(SETLEN) {
            return Err(eio());
        }
        self.inner.set_len(l)
    }
    fn sync_data(&self, e: bool) -> Result<(), io::Error> {
        if self.ctl.hit(SYNC) {
            return Err(eio());
        }
        self.inner.sync_data(e)
    }
    fn write(&self, o: u64, d: &[u8]) -> Result<(), io::Error> {
        if self.ctl.hit(WRITE) {
            return Err(eio());
        }
        if self.ctl.hit(PARTIAL) {
            let _ = self.inner.write(o, &d[..d.len() / 2]); // torn write, then error
            return Err(eio());
        }
        self.inner.write(o, d)
    }
}

fn val(seed: u64, i: u32) -> Vec<u8> {
    let len = 500 + ((seed * 7919 + i as u64 * 104729) % 5500) as usize;
    (0..len).map(|b| ((b as u64 + seed + i as u64 * 31) % 251) as u8).collect()
}

fn open_db(path: &Path, ctl: Arc<Ctl>, cache: Option<usize>) -> (Result<Database, redb::DatabaseError>, Arc<AtomicU32>, std::time::Duration) {
    let repaired = Arc::new(AtomicU32::new(0));
    let r2 = repaired.clone();
    let mut b = Builder::new();
    b.set_repair_callback(move |_| {
        r2.fetch_add(1, SeqCst);
    });
    if let Some(c) = cache {
        b.set_cache_size(c);
    }
    let t = Instant::now();
    let be = FailBackend::open(path, ctl);
    let r = match be {
        Ok(be) => b.create_with_backend(be),
        Err(e) => Err(e),
    };
    (r, repaired, t.elapsed())
}

fn append(db: &Database, step: u32, v: &[u8]) -> Result<(), String> {
    let w = db.begin_write().map_err(|e| format!("begin_write: {e:?}"))?;
    {
        let mut t = w.open_table(T).map_err(|e| format!("open_table: {e:?}"))?;
        t.insert((WF, step), v).map_err(|e| format!("insert: {e:?}"))?;
    }
    w.commit().map_err(|e| format!("commit: {e:?}"))
}

fn scan(db: &Database) -> Result<Vec<(u32, Vec<u8>)>, String> {
    let r = db.begin_read().map_err(|e| format!("begin_read: {e:?}"))?;
    let t = r.open_table(T).map_err(|e| format!("open_table: {e:?}"))?;
    let mut out = vec![];
    for e in t.iter().map_err(|e| format!("iter: {e:?}"))? {
        let (k, v) = e.map_err(|e| format!("entry: {e:?}"))?;
        out.push((k.value().1, v.value().to_vec()));
    }
    Ok(out)
}

fn short(s: &str) -> &str {
    &s[..s.len().min(70)]
}

fn main() {
    std::thread::spawn(|| {
        std::thread::sleep(std::time::Duration::from_secs(900));
        println!("WATCHDOG: spike hung >900s, aborting");
        std::process::exit(99);
    });
    let n = 10u32;
    let kinds = [("write", WRITE), ("sync", SYNC), ("partial-write", PARTIAL), ("set_len", SETLEN)];
    let mut tot = 0;
    let (mut trig, mut poisoned_w, mut reopen_ok, mut intact, mut torn, mut absent, mut present, mut next_ok, mut repaired_ct) =
        (0, 0, 0, 0, 0, 0, 0, 0, 0);
    let (mut rd_ok, mut rd_prev, mut rd_other) = (0, 0, 0);
    let mut errs = std::collections::BTreeMap::<String, u32>::new();
    println!("=== Q1/Q2 write-failure matrix: 4 kinds x 13 offsets = 52 seeds ===");
    for (ki, (kname, kind)) in kinds.iter().enumerate() {
        for k in 0..13i64 {
            let seed = (ki as u64) * 100 + k as u64;
            tot += 1;
            let dir = tempfile::tempdir().unwrap();
            let path: PathBuf = dir.path().join("j.redb");
            let ctl = Arc::new(Ctl::default());
            let (db, _, _) = open_db(&path, ctl.clone(), None);
            let db = db.unwrap();
            for i in 0..n {
                append(&db, i, &val(seed, i)).unwrap();
            }
            ctl.arm(*kind, k);
            let r = append(&db, n, &val(seed, n));
            let triggered = ctl.triggered.load(SeqCst) > 0;
            if !triggered {
                // k beyond the op count of this commit: no failure injected
                println!("seed {seed:3} {kname:13} k={k:2}: not triggered (commit {})", if r.is_ok() { "ok" } else { "ERR" });
                continue;
            }
            trig += 1;
            let first = r.clone().err().unwrap_or_else(|| "commit returned Ok despite injected failure".into());
            // storage healthy again (auto-disarmed). Probe the SAME Database.
            let w = append(&db, n + 1, &val(seed, n + 1));
            let w_prev = w.as_ref().err().map(|e| e.contains("PreviousIo")).unwrap_or(false);
            if w_prev {
                poisoned_w += 1;
            }
            let rd = scan(&db);
            match &rd {
                Ok(_) => rd_ok += 1,
                Err(e) if e.contains("PreviousIo") => rd_prev += 1,
                Err(_) => rd_other += 1,
            }
            *errs.entry(format!("{kname}: first={} | next_write={} | read={}", short(&first), w.as_ref().err().map(|e| short(e).to_string()).unwrap_or("OK".into()), rd.as_ref().err().map(|e| short(e).to_string()).unwrap_or("OK".into()))).or_default() += 1;
            drop(db);
            let (db2, rep, dur) = open_db(&path, Arc::new(Ctl::default()), None);
            let db2 = match db2 {
                Ok(d) => d,
                Err(e) => {
                    println!("seed {seed} REOPEN FAILED: {e:?}");
                    continue;
                }
            };
            reopen_ok += 1;
            if rep.load(SeqCst) > 0 {
                repaired_ct += 1;
            }
            let rows = scan(&db2).unwrap();
            let committed_ok = (0..n).all(|i| rows.iter().any(|(s, v)| *s == i && *v == val(seed, i)));
            let extra: Vec<_> = rows.iter().filter(|(s, _)| *s >= n).collect();
            let tornflag = extra.iter().any(|(s, v)| *v != val(seed, *s)) || rows.len() > n as usize + 1 || (extra.len() == 1 && extra[0].0 != n);
            if committed_ok {
                intact += 1;
            }
            if tornflag {
                torn += 1;
            }
            if extra.is_empty() {
                absent += 1;
            } else {
                present += 1;
            }
            // continue: next append succeeds, then another reopen is clean
            let step = rows.len() as u32;
            let ok = append(&db2, step, &val(seed, step)).is_ok();
            drop(db2);
            let (db3, rep3, _) = open_db(&path, Arc::new(Ctl::default()), None);
            let db3 = db3.unwrap();
            let rows3 = scan(&db3).unwrap();
            if ok && rows3.len() == rows.len() + 1 && rows3.iter().any(|(s, v)| *s == step && *v == val(seed, step)) && rep3.load(SeqCst) == 0 {
                next_ok += 1;
            }
            println!(
                "seed {seed:3} {kname:13} k={k:2}: first='{}' same-db write={} read={} | reopen {:?} repair_cb={} committed_intact={committed_ok} failed_txn={} torn={tornflag}",
                short(&first),
                if w_prev { "PreviousIo" } else if w.is_ok() { "OK(!)" } else { "other" },
                match &rd { Ok(_) => "ok".to_string(), Err(e) => short(e).to_string() },
                dur,
                rep.load(SeqCst),
                if extra.is_empty() { "absent" } else { "present-whole" },
            );
        }
    }
    println!("\nSUMMARY write-failure seeds: total={tot} triggered={trig} same_db_write_PreviousIo={poisoned_w}/{trig} same_db_read ok={rd_ok} PreviousIo={rd_prev} other={rd_other}");
    println!("  reopen_ok={reopen_ok}/{trig} repair_callback_fired={repaired_ct}/{reopen_ok} committed_all_intact={intact}/{reopen_ok} failed_txn absent={absent} present_whole={present} TORN={torn} next_append_ok_and_clean_reopen={next_ok}/{reopen_ok}");
    println!("  distinct same-db outcomes:");
    for (k, v) in &errs {
        println!("    {v:3}x {k}");
    }

    // ---- Q1: read failure poisons ----
    println!("\n=== Q1b: failure during READ poisons too (cache disabled so reads hit the backend) ===");
    {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("j.redb");
        let ctl = Arc::new(Ctl::default());
        {
            let (db, _, _) = open_db(&path, ctl.clone(), None);
            let db = db.unwrap();
            for i in 0..300 {
                append(&db, i, &val(9, i)).unwrap();
            }
        }
        let (db, _, _) = open_db(&path, ctl.clone(), Some(0));
        let db = db.unwrap();
        ctl.arm(READ, 0);
        let r1 = scan(&db);
        println!("read with injected EIO: {:?} (triggered={})", r1.as_ref().err().map(|e| short(e).to_string()), ctl.triggered.load(SeqCst));
        let r2 = scan(&db);
        println!("same-db read after storage healthy: {:?}", r2.as_ref().map(|r| r.len()).map_err(|e| short(e).to_string()));
        let r3 = append(&db, 300, &val(9, 300));
        println!("same-db write after storage healthy: {:?}", r3.as_ref().err().map(|e| short(e).to_string()));
        drop(db);
        let (db2, rep, dur) = open_db(&path, Arc::new(Ctl::default()), None);
        let db2 = db2.unwrap();
        let rows = scan(&db2).unwrap();
        println!("reopen: {} rows, all equal={} repair_cb={} open_time={:?}", rows.len(), rows.iter().all(|(s, v)| *v == val(9, *s)), rep.load(SeqCst), dur);
        println!("write after reopen: {:?}", append(&db2, 300, &val(9, 300)).is_ok());
    }

    // ---- Q2: reopen time on journal-sized file ----
    println!("\n=== Q2b: reopen time vs file size (after poison => repair; after clean drop => no repair) ===");
    for entries in [10_000u32, 100_000, 400_000] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("j.redb");
        let ctl = Arc::new(Ctl::default());
        let (db, _, _) = open_db(&path, ctl.clone(), None);
        let db = db.unwrap();
        let blob = vec![7u8; 400];
        let mut i = 0u32;
        while i < entries {
            let w = db.begin_write().unwrap();
            {
                let mut t = w.open_table(T).unwrap();
                for _ in 0..1000.min(entries - i) {
                    t.insert((WF, i), blob.as_slice()).unwrap();
                    i += 1;
                }
            }
            w.commit().unwrap();
        }
        // clean drop + reopen timing
        drop(db);
        let (db, rep, d_clean) = open_db(&path, ctl.clone(), None);
        let db = db.unwrap();
        let clean_rep = rep.load(SeqCst);
        // poison then drop then reopen
        ctl.arm(SYNC, 0);
        let _ = append(&db, entries, &blob);
        drop(db);
        let sz = std::fs::metadata(&path).unwrap().len();
        let (db, rep, d_poison) = open_db(&path, Arc::new(Ctl::default()), None);
        let db = db.unwrap();
        let n_rows = scan(&db).unwrap().len();
        println!("entries={entries:7} file={:6.1}MiB  reopen_after_clean_drop={d_clean:?} (repair_cb={clean_rep})  reopen_after_poison={d_poison:?} (repair_cb={}) rows_after={n_rows}", sz as f64 / 1048576.0, rep.load(SeqCst));
    }

    // ---- Q3: lock / exclusivity ----
    println!("\n=== Q3: reopen while handles / transactions exist ===");
    {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("j.redb");
        let ctl = Arc::new(Ctl::default());
        let (db, _, _) = open_db(&path, ctl.clone(), None);
        let db = db.unwrap();
        append(&db, 0, &val(1, 0)).unwrap();
        let (a, _, _) = open_db(&path, Arc::new(Ctl::default()), None);
        println!("(a) second open while first Database alive: {:?}", a.err().map(|e| format!("{e:?}")));
        let rt = db.begin_read().unwrap();
        ctl.arm(SYNC, 0);
        let _ = append(&db, 1, &val(1, 1));
        println!("    poisoned; outstanding ReadTransaction held");
        drop(db);
        let (b, _, _) = open_db(&path, Arc::new(Ctl::default()), None);
        println!("(b) reopen after drop(db) but ReadTransaction still alive: {:?}", b.as_ref().err().map(|e| format!("{e:?}")).unwrap_or("OK".into()));
        drop(b);
        drop(rt);
        let (c, _, _) = open_db(&path, Arc::new(Ctl::default()), None);
        println!("(c) reopen after ReadTransaction dropped: {}", if c.is_ok() { "OK" } else { "ERR" });
        let c = c.unwrap();
        let wt = c.begin_write().unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        let h = std::thread::spawn(move || {
            drop(c);
            let _ = tx.send(());
        });
        let blocked = rx.recv_timeout(std::time::Duration::from_secs(5)).is_err();
        println!("(d) drop(Database) while a WriteTransaction is outstanding: {}", if blocked { "BLOCKS (>5s, Drop waits for the write lock)" } else { "returned" });
        drop(wt);
        h.join().unwrap();
        let (d, _, _) = open_db(&path, Arc::new(Ctl::default()), None);
        println!("    reopen after WriteTransaction dropped and db dropped: {:?}", d.as_ref().err().map(|e| format!("{e:?}")).unwrap_or("OK".into()));
        drop(d);
        let arc = Arc::new(open_db(&path, Arc::new(Ctl::default()), None).0.unwrap());
        let arc2 = arc.clone();
        drop(arc);
        let (e, _, _) = open_db(&path, Arc::new(Ctl::default()), None);
        println!("(e) reopen while an Arc<Database> clone is alive: {:?}", e.as_ref().err().map(|e| format!("{e:?}")).unwrap_or("OK".into()));
        drop(arc2);
    }

    // ---- Q4: empirical classification ----
    println!("\n=== Q4: deterministic errors (empirical) ===");
    {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("j.redb");
        let (db, _, _) = open_db(&path, Arc::new(Ctl::default()), None);
        let db = db.unwrap();
        append(&db, 0, &val(1, 0)).unwrap();
        let other: TableDefinition<u64, u64> = TableDefinition::new("journal");
        let w = db.begin_write().unwrap();
        println!("TableTypeMismatch: {:?}", w.open_table(other).err().map(|e| format!("{e:?}").chars().take(90).collect::<String>()));
        drop(w);
        let missing: TableDefinition<u64, u64> = TableDefinition::new("nope");
        let r = db.begin_read().unwrap();
        println!("TableDoesNotExist: {:?}", r.open_table(missing).err().map(|e| format!("{e:?}")));
        drop(r);
        let w = db.begin_write().unwrap();
        {
            let _t1 = w.open_table(T).unwrap();
            println!("TableAlreadyOpen: {:?}", w.open_table(T).err().map(|e| format!("{e:?}").chars().take(60).collect::<String>()));
        }
        drop(w);
        drop(db);
        // garbage file
        let g = dir.path().join("g.redb");
        std::fs::write(&g, vec![0xABu8; 16384]).unwrap();
        let (d, _, _) = open_db(&g, Arc::new(Ctl::default()), None);
        println!("garbage file open: {:?}", d.as_ref().err().map(|e| format!("{e:?}")).unwrap_or("OK".into()));
        // mid-file corruption of a populated db
        let c = dir.path().join("c.redb");
        {
            let (d, _, _) = open_db(&c, Arc::new(Ctl::default()), None);
            let d = d.unwrap();
            for i in 0..200 {
                append(&d, i, &val(3, i)).unwrap();
            }
        }
        let mut bytes = std::fs::read(&c).unwrap();
        for b in bytes[40_000..48_000].iter_mut() {
            *b ^= 0xFF;
        }
        std::fs::write(&c, &bytes).unwrap();
        let (d, rep, _) = open_db(&c, Arc::new(Ctl::default()), None);
        match d {
            Err(e) => println!("mid-file corruption: open -> {e:?}"),
            Ok(d) => println!("mid-file corruption: open OK (repair_cb={}); scan -> {:?}", rep.load(SeqCst), scan(&d).map(|r| r.len()).map_err(|e| short(&e).to_string())),
        }
    }
}
