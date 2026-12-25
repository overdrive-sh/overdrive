//! Real-redb recovery of the workflow journal over a failing storage backend (ADR-0404, ADR-0406,
//! ADR-0407; `docs/feature/dst-seed-exploration/feature-delta.md` § "Journal port contract and
//! redb recovery" item 5).
//!
//! `RedbJournalStore::open_with` is built over a test-local `redb::StorageBackend` that wraps redb's
//! own `FileBackend` (a real file, a real `flock`) and fails the k-th matching operation of one kind
//! (write, `sync_data`, read), once or persistently, from a fault plan the test holds in an `Arc`.
//! The factory returns a fresh wrapper over the same plan on every open, so the adapter's drop and
//! lazy reopen go through the same code path as the first open. The model is
//! `spike-scratch/dst-redb-poison-recovery/`; the measured behaviour is
//! `docs/feature/dst-seed-exploration/spike/findings-redb-poison.md` (redb 2.6.3): a failed call
//! poisons the handle, a reopen heals it with every committed entry intact, and a commit that
//! returned `Err` is durable after a `sync_data` failure and absent after a write or read failure.
//!
//! This is the paired real-adapter proof for the conformance driver's journal double
//! (`workflow_runtime/quint_terminal.rs`): the `sync_data` row of the fault table shows that a
//! failed append may have committed (ADR-0407).
//!
//! Lane: `integration-tests` (a real file in a temp directory; no node-global state).

#![allow(
    clippy::expect_used,
    clippy::panic,
    clippy::doc_markdown,
    reason = "a recovery test asserts its own preconditions; protocol names are prose"
)]

use std::fs::OpenOptions;
use std::io;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU32, Ordering};

use overdrive_core::id::ContentHash;
use overdrive_testing::placement;
use redb::StorageBackend;
use redb::backends::FileBackend;
use tempfile::TempDir;

use super::{
    JournalCommand, JournalStore, JournalStoreError, LoadedEntry, RedbJournalStore, WorkflowId,
};

placement!(host_pure);

// ----- the fault plan and the failing backend ----------------------------------------------------

/// The kind of backend operation a fault plan fails.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FaultKind {
    Write,
    SyncData,
    Read,
}

impl FaultKind {
    const fn code(self) -> u32 {
        match self {
            Self::Write => 1,
            Self::SyncData => 2,
            Self::Read => 3,
        }
    }
}

/// The plan every wrapper the factory returns shares: which operation kind fails, after how many
/// matching operations, once or persistently, and counters the tests assert on.
#[derive(Debug, Default)]
struct FaultPlan {
    /// `FaultKind::code`, or 0 for none.
    armed: AtomicU32,
    /// Matching operations to let through before the failing one.
    skip: AtomicI64,
    persistent: AtomicBool,
    /// Operations the plan failed since it was last armed.
    triggered: AtomicU32,
    /// Times the factory ran (the first open and every reopen).
    backend_opens: AtomicU32,
    /// Times the file lock refused a (re)open: the adapter's own handle was still alive.
    lock_conflicts: AtomicU32,
    /// While set the factory fails with a transient `io::Error` instead of opening the file.
    open_fails: AtomicBool,
}

impl FaultPlan {
    /// Fail the `skip`-th (0-based) matching operation of `kind` once, then heal.
    fn fail_once(&self, kind: FaultKind, skip: i64) {
        self.triggered.store(0, Ordering::SeqCst);
        self.persistent.store(false, Ordering::SeqCst);
        self.skip.store(skip, Ordering::SeqCst);
        self.armed.store(kind.code(), Ordering::SeqCst);
    }

    /// Fail every matching operation of `kind` until [`FaultPlan::heal`].
    fn fail_always(&self, kind: FaultKind) {
        self.triggered.store(0, Ordering::SeqCst);
        self.persistent.store(true, Ordering::SeqCst);
        self.armed.store(kind.code(), Ordering::SeqCst);
    }

    fn heal(&self) {
        self.armed.store(0, Ordering::SeqCst);
        self.persistent.store(false, Ordering::SeqCst);
    }

    fn hit(&self, kind: FaultKind) -> bool {
        if self.armed.load(Ordering::SeqCst) != kind.code() {
            return false;
        }
        if self.persistent.load(Ordering::SeqCst) {
            self.triggered.fetch_add(1, Ordering::SeqCst);
            return true;
        }
        if self.skip.fetch_sub(1, Ordering::SeqCst) == 0 {
            self.armed.store(0, Ordering::SeqCst);
            self.triggered.fetch_add(1, Ordering::SeqCst);
            return true;
        }
        false
    }

    fn triggered(&self) -> u32 {
        self.triggered.load(Ordering::SeqCst)
    }

    fn backend_opens(&self) -> u32 {
        self.backend_opens.load(Ordering::SeqCst)
    }

    fn lock_conflicts(&self) -> u32 {
        self.lock_conflicts.load(Ordering::SeqCst)
    }

    /// Make every factory call fail transiently (`true`) or work again (`false`).
    fn set_open_fails(&self, fails: bool) {
        self.open_fails.store(fails, Ordering::SeqCst);
    }
}

/// redb's own `FileBackend` behind the plan: every operation first asks the plan whether it fails.
#[derive(Debug)]
struct FailingBackend {
    inner: FileBackend,
    plan: Arc<FaultPlan>,
}

fn injected(kind: FaultKind) -> io::Error {
    io::Error::other(format!("injected {kind:?} failure"))
}

impl StorageBackend for FailingBackend {
    fn len(&self) -> Result<u64, io::Error> {
        self.inner.len()
    }

    fn read(&self, offset: u64, len: usize) -> Result<Vec<u8>, io::Error> {
        if self.plan.hit(FaultKind::Read) {
            return Err(injected(FaultKind::Read));
        }
        self.inner.read(offset, len)
    }

    fn set_len(&self, len: u64) -> Result<(), io::Error> {
        self.inner.set_len(len)
    }

    fn sync_data(&self, eventual: bool) -> Result<(), io::Error> {
        if self.plan.hit(FaultKind::SyncData) {
            return Err(injected(FaultKind::SyncData));
        }
        self.inner.sync_data(eventual)
    }

    fn write(&self, offset: u64, data: &[u8]) -> Result<(), io::Error> {
        if self.plan.hit(FaultKind::Write) {
            return Err(injected(FaultKind::Write));
        }
        self.inner.write(offset, data)
    }
}

/// The factory body: open (or create) the file, take redb's `flock` through `FileBackend::new`, wrap.
fn open_backend(path: &Path, plan: &Arc<FaultPlan>) -> io::Result<FailingBackend> {
    plan.backend_opens.fetch_add(1, Ordering::SeqCst);
    if plan.open_fails.load(Ordering::SeqCst) {
        return Err(io::Error::new(io::ErrorKind::PermissionDenied, "injected open failure"));
    }
    let file = OpenOptions::new().read(true).write(true).create(true).truncate(false).open(path)?;
    let inner = FileBackend::new(file).map_err(|err| {
        if matches!(err, redb::DatabaseError::DatabaseAlreadyOpen) {
            plan.lock_conflicts.fetch_add(1, Ordering::SeqCst);
        }
        io::Error::other(err)
    })?;
    Ok(FailingBackend { inner, plan: Arc::clone(plan) })
}

fn try_open_store(
    path: &Path,
    plan: &Arc<FaultPlan>,
) -> Result<RedbJournalStore, JournalStoreError> {
    let path = path.to_path_buf();
    let plan = Arc::clone(plan);
    RedbJournalStore::open_with(move || open_backend(&path, &plan))
}

fn open_store(path: &Path, plan: &Arc<FaultPlan>) -> RedbJournalStore {
    try_open_store(path, plan).expect("open the journal store")
}

// ----- entries and the fixture -------------------------------------------------------------------

fn instance() -> WorkflowId {
    WorkflowId::new("wf-recovery-0001").expect("valid id")
}

fn started() -> LoadedEntry {
    LoadedEntry::Command(JournalCommand::Started {
        spec_digest: ContentHash::of(b"recovery-spec"),
        input_digest: ContentHash::of(b"recovery-input"),
    })
}

fn run_result(nonce: &str) -> LoadedEntry {
    LoadedEntry::Command(JournalCommand::RunResult {
        name: "provision".to_string(),
        result_digest: ContentHash::of(nonce.as_bytes()),
        result_bytes: nonce.as_bytes().to_vec(),
    })
}

/// The three entries committed before any fault.
fn committed() -> Vec<LoadedEntry> {
    vec![started(), run_result("first"), run_result("second")]
}

/// The entry the faulting call appends.
fn faulting_entry() -> LoadedEntry {
    run_result("faulting")
}

/// An entry appended after the heal.
fn later_entry() -> LoadedEntry {
    run_result("later")
}

/// A journal holding [`committed`], reopened so its cache is cold (the next read goes to the file),
/// with a plan that is healthy.
struct Fixture {
    store: RedbJournalStore,
    plan: Arc<FaultPlan>,
    id: WorkflowId,
    _dir: TempDir,
}

impl Fixture {
    async fn cold() -> Self {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("workflow-journal.redb");
        let plan = Arc::new(FaultPlan::default());
        let id = instance();
        {
            let warm = open_store(&path, &plan);
            for entry in committed() {
                warm.append(&id, &entry).await.expect("commit an entry before any fault");
            }
        }
        let store = open_store(&path, &plan);
        Self { store, plan, id, _dir: dir }
    }

    async fn entries(&self) -> Vec<LoadedEntry> {
        self.store.load_journal(&self.id).await.expect("load the journal")
    }
}

/// The call a fault case makes while the fault is armed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Call {
    Append,
    Load,
}

/// One row of the fault table. `landed` is whether the failed append is durable after the heal
/// (`findings-redb-poison.md`: a `sync_data` failure leaves the whole transaction present; a write
/// or read failure leaves it absent).
#[derive(Debug, Clone, Copy)]
struct Case {
    kind: FaultKind,
    call: Call,
    landed: bool,
}

const CASES: [Case; 4] = [
    Case { kind: FaultKind::Write, call: Call::Append, landed: false },
    Case { kind: FaultKind::SyncData, call: Call::Append, landed: true },
    Case { kind: FaultKind::Read, call: Call::Append, landed: false },
    Case { kind: FaultKind::Read, call: Call::Load, landed: false },
];

async fn faulting_call(fx: &Fixture, call: Call) -> Result<(), JournalStoreError> {
    match call {
        Call::Append => fx.store.append(&fx.id, &faulting_entry()).await,
        Call::Load => fx.store.load_journal(&fx.id).await.map(|_| ()),
    }
}

fn is_retryable_io(err: &JournalStoreError) -> bool {
    matches!(err, JournalStoreError::Io(_))
}

// ----- the cases ---------------------------------------------------------------------------------

/// (a) The failing storage call returns the retryable `Io`, whichever backend operation failed; the
/// call after it succeeds and every entry committed earlier survives; the handle the failure
/// poisoned was dropped and reopened, so a write works again too.
#[tokio::test]
#[should_panic(expected = "RedbJournalStore::open_with is not implemented")]
async fn a_failed_storage_call_returns_a_retryable_io_error_and_the_next_call_succeeds() {
    for case in CASES {
        let fx = Fixture::cold().await;
        let opens_before = fx.plan.backend_opens();
        fx.plan.fail_once(case.kind, 0);
        let err = faulting_call(&fx, case.call)
            .await
            .expect_err(&format!("{case:?}: the failing call must return an error"));
        assert!(is_retryable_io(&err), "{case:?}: expected the retryable Io, got {err:?}");
        assert_eq!(fx.plan.triggered(), 1, "{case:?}: the fault must have fired exactly once");
        assert_eq!(
            fx.plan.backend_opens(),
            opens_before,
            "{case:?}: the failing call is not re-run: the reopen is lazy, paid by the next call"
        );

        let after_fault = fx.entries().await;
        assert_eq!(
            fx.plan.backend_opens(),
            opens_before + 1,
            "{case:?}: the failed call dropped the database and the next call reopened it once"
        );
        assert_eq!(fx.plan.lock_conflicts(), 0, "{case:?}: the reopen found no live handle");

        let landed = case.call == Call::Append && case.landed;
        let mut expected = committed();
        if landed {
            expected.push(faulting_entry());
        }
        assert_eq!(after_fault, expected, "{case:?}: the entries after the fault");

        fx.store
            .append(&fx.id, &later_entry())
            .await
            .unwrap_or_else(|err| panic!("{case:?}: the append after the fault failed: {err:?}"));
        let mut expected_after_append = expected;
        expected_after_append.push(later_entry());
        assert_eq!(
            fx.entries().await,
            expected_after_append,
            "{case:?}: the entries after the next append"
        );
    }
}

/// (b) A persistent fault returns `Io` from every call, the reopens included, and never a refusal
/// to reopen because the adapter's own handle is alive; once the plan heals the next call succeeds
/// and nothing committed was lost.
#[tokio::test]
#[should_panic(expected = "RedbJournalStore::open_with is not implemented")]
async fn a_persistent_fault_fails_every_call_with_io_until_the_disk_heals() {
    for kind in [FaultKind::Write, FaultKind::SyncData, FaultKind::Read] {
        let fx = Fixture::cold().await;
        let p = committed().len();
        let opens_before = fx.plan.backend_opens();
        fx.plan.fail_always(kind);

        for attempt in 0..5 {
            let err = fx.store.append(&fx.id, &faulting_entry()).await.expect_err(&format!(
                "{kind:?}: attempt {attempt} must fail while the disk is faulty"
            ));
            assert!(is_retryable_io(&err), "{kind:?}: attempt {attempt}: expected Io, got {err:?}");
        }

        assert!(
            fx.plan.backend_opens() - opens_before >= 2,
            "{kind:?}: the adapter must have dropped and reopened its database while the fault persisted"
        );
        assert_eq!(
            fx.plan.lock_conflicts(),
            0,
            "{kind:?}: a reopen must never find the adapter's own handle still alive"
        );

        fx.plan.heal();
        let after_heal = fx.entries().await;
        assert_eq!(&after_heal[..p], committed().as_slice(), "{kind:?}: every entry survives");
        if kind == FaultKind::SyncData {
            // A failed `sync_data` leaves each attempted commit durable.
            assert!(after_heal.len() <= p + 5, "{kind:?}: at most the five attempts landed");
        } else {
            assert_eq!(after_heal.len(), p, "{kind:?}: no failed append landed");
        }
    }
}

/// (c) A file that is not a redb file refuses `open_with` with `Unusable`, and the refusal is not
/// retried.
#[test]
#[should_panic(expected = "RedbJournalStore::open_with is not implemented")]
fn a_file_that_is_not_a_redb_file_is_refused_as_unusable_and_not_retried() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("workflow-journal.redb");
    std::fs::write(&path, vec![b'A'; 8192]).expect("write a file that is not a redb file");
    let plan = Arc::new(FaultPlan::default());

    match try_open_store(&path, &plan) {
        Err(JournalStoreError::Unusable { .. }) => {}
        Err(other) => panic!("expected Unusable for a file that is not a redb file, got {other:?}"),
        Ok(_) => panic!("a file that is not a redb file must not open"),
    }
    assert_eq!(plan.backend_opens(), 1, "a deterministic refusal is not retried");
}

/// (d) A failed open is a retryable `Io` and leaves the slot empty: a first open whose factory
/// fails transiently returns `Io` (an `io::Error` of any kind but `InvalidData`), and so does the
/// reopen after a failed storage call; the call after the factory heals reopens and sees every
/// committed entry.
#[tokio::test]
#[should_panic(expected = "RedbJournalStore::open_with is not implemented")]
async fn an_open_that_fails_for_a_transient_cause_is_a_retryable_io_error_and_the_next_call_reopens()
 {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("workflow-journal.redb");
    let plan = Arc::new(FaultPlan::default());

    plan.set_open_fails(true);
    match try_open_store(&path, &plan) {
        Err(JournalStoreError::Io(_)) => {}
        Err(other) => panic!("a transient open failure must be the retryable Io, got {other:?}"),
        Ok(_) => panic!("the first open must fail while the factory fails"),
    }
    plan.set_open_fails(false);

    let fx = Fixture::cold().await;
    fx.plan.fail_once(FaultKind::Write, 0);
    let err = faulting_call(&fx, Call::Append).await.expect_err("the faulting append must fail");
    assert!(is_retryable_io(&err), "expected the retryable Io, got {err:?}");

    fx.plan.set_open_fails(true);
    let opens_before = fx.plan.backend_opens();
    let err = fx.store.load_journal(&fx.id).await.expect_err("the reopen must fail");
    assert!(is_retryable_io(&err), "a failed reopen must be the retryable Io, got {err:?}");
    let err = fx.store.append(&fx.id, &later_entry()).await.expect_err("the slot is still empty");
    assert!(is_retryable_io(&err), "the next call retries the open, got {err:?}");
    assert_eq!(
        fx.plan.backend_opens() - opens_before,
        2,
        "every call on an empty slot attempts the open again"
    );

    fx.plan.set_open_fails(false);
    assert_eq!(fx.entries().await, committed(), "the reopen sees every committed entry");
}

/// (e) A deterministic error keeps the database: a stored entry that cannot be decoded returns
/// `Decode` on every call, never the retryable `Io`, and neither drops nor reopens the database,
/// so a call on another instance succeeds without a reopen.
#[tokio::test]
#[should_panic(expected = "RedbJournalStore::open_with is not implemented")]
async fn a_deterministic_error_keeps_the_open_database_and_is_not_retried_as_io() {
    const JOURNAL: redb::TableDefinition<(&str, u32), &[u8]> =
        redb::TableDefinition::new("__wf_journal__");
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("workflow-journal.redb");
    let plan = Arc::new(FaultPlan::default());
    let id = instance();
    let other = WorkflowId::new("wf-recovery-0002").expect("valid id");
    {
        let warm = open_store(&path, &plan);
        for entry in committed() {
            warm.append(&id, &entry).await.expect("commit an entry before the corruption");
        }
    }
    {
        let db = redb::Database::create(&path).expect("open the file directly");
        let tx = db.begin_write().expect("begin a write");
        {
            let mut table = tx.open_table(JOURNAL).expect("open the journal table");
            let garbage: &[u8] = &[0xff, 0xff, 0xff];
            table.insert((id.as_str(), 3u32), garbage).expect("store an undecodable entry");
        }
        tx.commit().expect("commit the undecodable entry");
    }

    let store = open_store(&path, &plan);
    let opens_before = plan.backend_opens();
    for attempt in 0..2 {
        match store.load_journal(&id).await {
            Err(JournalStoreError::Decode(_)) => {}
            result => panic!("attempt {attempt}: expected Decode, got {result:?}"),
        }
    }
    store.append(&other, &started()).await.expect("another instance is unaffected");
    assert_eq!(store.load_journal(&other).await.expect("load the other instance"), vec![started()]);
    assert_eq!(
        plan.backend_opens(),
        opens_before,
        "a deterministic error neither drops nor reopens the database"
    );
}
