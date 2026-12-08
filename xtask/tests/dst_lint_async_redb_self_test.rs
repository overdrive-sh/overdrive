//! Self-test: the blocking redb transaction inside `async fn` lint clause
//! for `adapter-host`-class crates.
//!
//! `begin_write` / `begin_read` open a redb transaction that blocks the
//! calling thread (and `commit` fsyncs). Inside an `async fn`, `async {}`
//! block or `async` closure that stalls a tokio worker. The dst-lint
//! scanner enforces this at PR time; the escape is a sync closure handed
//! to `tokio::task::spawn_blocking`, or a sync helper.
//!
//! The tests drive the in-process scanner entry point:
//!
//! 1. `begin_write()` / `begin_read()` in an `async fn` → flagged
//! 2. In an `impl` block's `async fn`, an `async move {}` block, an
//!    `async` closure, an `#[async_trait]` impl method → flagged
//! 3. Inside a sync `fn`, inside a sync closure handed to
//!    `spawn_blocking` within an `async fn`, inside `#[cfg(test)]`
//!    items → NOT flagged
//! 4. A bare `.commit()` in an `async fn` → NOT flagged (detection is
//!    the `begin_*` root only)
//!
//! Gated behind the `integration-tests` feature — see the feature
//! comment in `xtask/Cargo.toml` for rationale.

#![cfg(feature = "integration-tests")]
#![allow(clippy::expect_used)]

use xtask::dst_lint::{BannedKind, scan_source_async_redb};

use overdrive_testing::overdrive_test_default;

overdrive_test_default!(host_pure);

fn scan(source: &str) -> Vec<xtask::dst_lint::Violation> {
    scan_source_async_redb(source, "fixture.rs").expect("scan_source_async_redb must succeed")
}

// -----------------------------------------------------------------------------
// Positive cases — a redb transaction opened in async context is flagged
// -----------------------------------------------------------------------------

#[test]
fn flags_begin_write_inside_free_async_fn() {
    let violations = scan(
        "pub async fn save(db: Db) {\n\
            let txn = db.begin_write().unwrap();\n\
            txn.commit().unwrap();\n\
        }\n",
    );
    assert_eq!(violations.len(), 1, "got {violations:?}");
    assert_eq!(violations[0].kind, BannedKind::BlockingRedbInAsync);
    assert_eq!(violations[0].banned_path, ".begin_write()");
    assert_eq!(violations[0].replacement_trait, "tokio::task::spawn_blocking");
}

#[test]
fn flags_begin_read_inside_async_fn() {
    let violations = scan(
        "pub async fn load(db: Db) {\n\
            let txn = db.begin_read().unwrap();\n\
        }\n",
    );
    assert_eq!(violations.len(), 1, "got {violations:?}");
    assert_eq!(violations[0].banned_path, ".begin_read()");
}

#[test]
fn flags_begin_write_inside_async_method_on_impl_block() {
    let violations = scan(
        "pub struct Store;\n\
        impl Store {\n\
            pub async fn put(&self) {\n\
                let _t = self.db.begin_write().unwrap();\n\
            }\n\
        }\n",
    );
    assert_eq!(violations.len(), 1, "got {violations:?}");
}

#[test]
fn flags_begin_write_inside_async_move_block() {
    let violations = scan(
        "pub fn launch(db: Db) -> impl core::future::Future<Output = ()> {\n\
            async move {\n\
                let _t = db.begin_write().unwrap();\n\
            }\n\
        }\n",
    );
    assert_eq!(violations.len(), 1, "got {violations:?}");
}

#[test]
fn flags_begin_write_inside_async_closure() {
    let violations = scan(
        "pub fn launch(db: Db) {\n\
            let _f = async || { let _t = db.begin_write().unwrap(); };\n\
        }\n",
    );
    assert_eq!(violations.len(), 1, "got {violations:?}");
}

#[test]
fn flags_begin_write_inside_async_trait_impl_method() {
    let violations = scan(
        "#[async_trait]\n\
        impl Port for Store {\n\
            async fn put(&self) {\n\
                let _t = self.db.begin_write().unwrap();\n\
                let _r = self.db.begin_read().unwrap();\n\
            }\n\
        }\n",
    );
    assert_eq!(violations.len(), 2, "got {violations:?}");
    assert_eq!(violations[0].kind, BannedKind::BlockingRedbInAsync);
    assert_eq!(violations[0].banned_path, ".begin_write()");
    assert_eq!(violations[1].banned_path, ".begin_read()");
}

// -----------------------------------------------------------------------------
// Negative cases — sync contexts, escape hatches, and non-detections
// -----------------------------------------------------------------------------

#[test]
fn permits_begin_write_inside_sync_fn() {
    let violations = scan(
        "pub fn save(db: Db) {\n\
            let txn = db.begin_write().unwrap();\n\
            txn.commit().unwrap();\n\
        }\n",
    );
    assert!(violations.is_empty(), "got {violations:?}");
}

#[test]
fn permits_begin_write_inside_spawn_blocking_sync_closure_inside_async_fn() {
    let violations = scan(
        "pub async fn save(db: Db) {\n\
            tokio::task::spawn_blocking(move || {\n\
                let txn = db.begin_write().unwrap();\n\
                txn.commit().unwrap();\n\
            }).await.unwrap();\n\
        }\n",
    );
    assert!(violations.is_empty(), "got {violations:?}");
}

#[test]
fn permits_begin_write_inside_cfg_test_async_test() {
    let violations = scan(
        "#[cfg(test)]\n\
        mod tests {\n\
            #[tokio::test]\n\
            async fn check() {\n\
                let _t = db().begin_write().unwrap();\n\
            }\n\
        }\n",
    );
    assert!(violations.is_empty(), "got {violations:?}");
}

#[test]
fn permits_begin_write_inside_cfg_test_attributed_fn() {
    let violations = scan(
        "#[cfg(test)]\n\
        #[tokio::test]\n\
        async fn check() {\n\
            let _t = db().begin_write().unwrap();\n\
        }\n",
    );
    assert!(violations.is_empty(), "got {violations:?}");
}

#[test]
fn permits_bare_commit_inside_async_fn() {
    // `commit` is too generic a name to detect; the `begin_*` root covers
    // the chain.
    let violations = scan(
        "pub async fn run(txn: Txn) {\n\
            txn.commit().unwrap();\n\
        }\n",
    );
    assert!(violations.is_empty(), "got {violations:?}");
}
