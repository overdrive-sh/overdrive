//! The typed schedule file (ADR-0398): the persisted form of one planned run.
//!
//! SCAFFOLD: true — DISTILL for `dst-seed-exploration`. `ScheduleFile::read` / `write` and
//! `ScheduleFileError` are the public surface pinned in
//! `docs/feature/dst-seed-exploration/feature-delta.md` § "Schedule file". The fields are
//! private; the error's variants are pinned too.

use std::path::{Path, PathBuf};

/// A planned run: invariant, seed, git sha, the run-time draws and the rows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScheduleFile {
    _scaffold: (),
}

impl ScheduleFile {
    /// Read and parse a schedule file. A parse failure and an I/O failure are distinct errors;
    /// each carries the path.
    pub fn read(path: &Path) -> Result<Self, ScheduleFileError> {
        let _ = path;
        panic!("RED scaffold: ScheduleFile::read is not implemented (ADR-0398)")
    }

    /// Write the schedule as TOML.
    #[expect(clippy::unused_self, reason = "RED scaffold until DELIVER implements write")]
    pub fn write(&self, path: &Path) -> Result<(), ScheduleFileError> {
        let _ = path;
        panic!("RED scaffold: ScheduleFile::write is not implemented (ADR-0398)")
    }
}

/// Distinguishes an I/O failure from a parse failure; each carries the path, and `Display` names
/// it.
#[derive(Debug, thiserror::Error)]
pub enum ScheduleFileError {
    /// The file could not be read or written.
    #[error("schedule file {}: I/O error: {source}", path.display())]
    Io {
        /// The file.
        path: PathBuf,
        /// The underlying failure.
        source: std::io::Error,
    },
    /// The file is not a valid schedule.
    #[error("schedule file {}: parse error: {detail}", path.display())]
    Parse {
        /// The file.
        path: PathBuf,
        /// What did not parse.
        detail: String,
    },
}
