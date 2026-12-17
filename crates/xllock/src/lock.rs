//! The series lock and the holder record beside it.

use std::fs::{File, OpenOptions, TryLockError};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::{activity, run::EditMessage, series::SeriesRef};

/// How often a busy lock is retried.
pub const POLL: Duration = Duration::from_millis(100);

/// An exclusive operating-system lock on `.xllock/<series>.lock`, held
/// until this value is dropped or the process dies.
#[derive(Debug)]
pub struct SeriesLock {
    _file: File,
}

pub(crate) fn open_lock_file(path: &Path) -> std::io::Result<File> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    OpenOptions::new().read(true).write(true).create(true).truncate(false).open(path)
}

impl SeriesLock {
    /// Takes the lock, retrying every [`POLL`] for up to `wait`. `Ok(None)`
    /// when another process still holds it after `wait`.
    pub fn acquire(path: &Path, wait: Duration) -> std::io::Result<Option<Self>> {
        Self::retry(path, wait, || Ok(true), || None)
    }

    /// Check for a reservation *after* taking the writer lock, on every
    /// attempt. The successful test is the admission point. A person
    /// registering later waits for this writer, but no queued writer can
    /// slip past a registered request. Never sleep holding the writer lock.
    pub(crate) fn writer(
        series: &SeriesRef,
        wait: Duration,
        label: Option<&str>,
        message: &EditMessage,
    ) -> std::io::Result<Option<Self>> {
        let manual = series.manual_path();
        // Register only on actual contention. The handle dies before the
        // caller starts its turn, including on errors and timeout.
        Self::retry(
            &series.lock_path(),
            wait,
            || Ok(!Self::is_held(&manual)?),
            || activity::register(series, label, message).ok(),
        )
    }

    fn retry(
        path: &Path,
        wait: Duration,
        admit: impl Fn() -> std::io::Result<bool>,
        register: impl FnOnce() -> Option<File>,
    ) -> std::io::Result<Option<Self>> {
        let file = open_lock_file(path)?;
        let registration = std::cell::LazyCell::new(register);
        // A wait too long to represent is no deadline at all.
        let deadline = Instant::now().checked_add(wait);
        #[cfg(debug_assertions)]
        let mut signal = std::env::var_os("XLLOCK_FIXTURE_WAITING").is_some();
        loop {
            match file.try_lock() {
                Ok(()) if admit()? => return Ok(Some(Self { _file: file })),
                Ok(()) => file.unlock()?,
                Err(TryLockError::WouldBlock) => {}
                Err(TryLockError::Error(e)) => return Err(e),
            }
            #[cfg(debug_assertions)]
            if std::mem::take(&mut signal) {
                eprintln!("waiting");
            }
            let now = Instant::now();
            if deadline.is_some_and(|limit| now >= limit) {
                return Ok(None);
            }
            std::cell::LazyCell::force(&registration);
            std::thread::sleep(deadline.map_or(POLL, |limit| POLL.min(limit - now)));
        }
    }

    /// Whether another process holds the lock now. It is checked by taking
    /// the lock and letting it go at once, so a `run` that polls at that
    /// instant retries [`POLL`] later.
    pub fn is_held(path: &Path) -> std::io::Result<bool> {
        let file = match OpenOptions::new().read(true).write(true).open(path) {
            Ok(file) => file,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
            Err(e) => return Err(e),
        };
        match file.try_lock() {
            Ok(()) => Ok(false),
            Err(TryLockError::WouldBlock) => Ok(true),
            Err(TryLockError::Error(e)) => Err(e),
        }
    }
}

/// Who holds a series lock, written after the lock is taken and removed
/// before it is released. A separate file because a locked file cannot be
/// read by another process on Windows. A record whose lock is free was left
/// by a killed run and means nothing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HolderRecord {
    /// Set by the manual protocol only. Labels are caller-supplied.
    #[serde(default)]
    pub manual: bool,
    /// The caller's `--holder` label.
    pub label: Option<String>,
    /// Absent on holders running a version before 0.2.0.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    pub pid: u32,
    pub run_id: String,
    pub started_at: jiff::Timestamp,
    /// The base's file name.
    pub base: String,
    /// The output's file name.
    pub output: String,
    /// Where the child saves.
    pub staged: PathBuf,
}

impl HolderRecord {
    /// The record at `path`, or `None` when it is missing or unreadable.
    pub fn read(path: &Path) -> Option<Self> {
        serde_json::from_slice(&std::fs::read(path).ok()?).ok()
    }
}

/// A written holder record, removed when dropped.
#[derive(Debug)]
pub struct HolderFile {
    path: PathBuf,
}

impl HolderFile {
    /// Writes the record whole: to a temporary file first, then renamed
    /// over any record a killed run left, so a reader never sees half of it.
    pub fn write(path: PathBuf, record: &HolderRecord) -> std::io::Result<Self> {
        let file = Self { path };
        file.rewrite(record)?;
        Ok(file)
    }

    /// Replaces the record whole, for a holder whose base or output moved on.
    pub fn rewrite(&self, record: &HolderRecord) -> std::io::Result<()> {
        let mut text = serde_json::to_vec_pretty(record).map_err(std::io::Error::other)?;
        text.push(b'\n');
        let mut temporary = self.path.clone().into_os_string();
        temporary.push(".tmp");
        std::fs::write(&temporary, text)?;
        std::fs::rename(&temporary, &self.path)
    }
}

impl Drop for HolderFile {
    fn drop(&mut self) {
        // Nothing to report: a record left behind is ignored once its lock
        // is free.
        let _ = std::fs::remove_file(&self.path);
    }
}
