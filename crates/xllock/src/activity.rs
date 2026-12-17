//! Discovery is advisory. Admission always uses the existing writer lock
//! and Explorer reservation, never a marker, waiter record or process ID.

use std::fs::{File, OpenOptions};
use std::io::{self, Read as _, Write as _};
use std::os::windows::fs::{MetadataExt as _, OpenOptionsExt as _};
use std::path::Path;
use std::time::{Duration, Instant};

use jiff::Timestamp;
use serde::{Deserialize, Serialize};

use crate::error::{Error, NoSeriesReason};
use crate::lock::{HolderRecord, SeriesLock};
use crate::run::EditMessage;
use crate::series::SeriesRef;
use crate::status::{LockState, lock_state};
use crate::{Notice, unpublished_notices};

const DELETE_ON_CLOSE: u32 = 0x0400_0000;
const SHARE_READ: u32 = 1;
const SHARE_WRITE: u32 = 2;
pub(crate) const REPARSE_POINT: u32 = 0x400;

pub(crate) fn create_temporary(path: &Path) -> io::Result<File> {
    OpenOptions::new().write(true).create_new(true).custom_flags(DELETE_ON_CLOSE).share_mode(SHARE_READ).open(path)
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Waiter {
    pub label: String,
    pub message: String,
    pub started_at: Timestamp,
    pub pid: u32,
    pub run_id: String,
}

#[derive(Serialize, Deserialize)]
struct Registration {
    key: String,
    #[serde(flatten)]
    waiter: Waiter,
}

pub(crate) fn plain_directory(path: &Path) -> io::Result<()> {
    let info = std::fs::symlink_metadata(path)?;
    if !info.is_dir() || info.file_attributes() & REPARSE_POINT != 0 {
        return Err(io::Error::other("expected a local directory without redirection"));
    }
    Ok(())
}

pub(crate) fn register(series: &SeriesRef, label: Option<&str>, message: &EditMessage) -> io::Result<File> {
    let state = series.state_dir();
    plain_directory(&state)?;
    let dir = state.join("waiters");
    if let Err(error) = std::fs::create_dir(&dir)
        && error.kind() != io::ErrorKind::AlreadyExists
    {
        return Err(error);
    }
    plain_directory(&dir)?;
    let started_at = Timestamp::now();
    let pid = std::process::id();
    let run_id = format!("{pid}-{}", started_at.as_nanosecond());
    let mut file = create_temporary(&dir.join(format!("{run_id}.json")))?;
    let label = label.map(str::trim).filter(|s| !s.is_empty()).unwrap_or("CLI");
    let record = Registration {
        key: series.key(),
        waiter: Waiter { label: label.to_owned(), message: message.0.clone(), started_at, pid, run_id },
    };
    file.write_all(&serde_json::to_vec(&record)?)?;
    Ok(file)
}

fn live_waiter(path: &Path, key: &str) -> Option<Waiter> {
    // A copied or abandoned JSON file has no owner holding delete access.
    // An ordinary read without delete sharing succeeds for such a file.
    let probe = OpenOptions::new().read(true).share_mode(SHARE_READ | SHARE_WRITE).open(path).err()?;
    if probe.raw_os_error() != Some(32) {
        return None;
    }
    let bytes = io::BufReader::new(File::open(path).ok()?.take(256 * 1024));
    let record: Registration = serde_json::from_reader(bytes).ok()?;
    (record.key == key && path.file_stem()?.to_str()? == record.waiter.run_id).then_some(record.waiter)
}

/// Partial, disappearing and unreadable records never block the writer.
pub fn waiters(series: &SeriesRef) -> Vec<Waiter> {
    let state = series.state_dir();
    let dir = state.join("waiters");
    if plain_directory(&state).is_err() || plain_directory(&dir).is_err() {
        return Vec::new();
    }
    let Ok(files) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let key = series.key();
    let mut out: Vec<_> = files
        .flatten()
        .filter_map(|entry| {
            let path = entry.path();
            if path.extension()? != "json"
                || !entry.file_type().ok()?.is_file()
                || entry.metadata().ok()?.file_attributes() & REPARSE_POINT != 0
            {
                return None;
            }
            live_waiter(&path, &key)
        })
        .collect();
    out.sort_by_key(|w| w.started_at);
    out
}

fn latest(series: &SeriesRef, path: &Path) -> Result<String, Error> {
    series
        .members()?
        .pop()
        .map(|m| m.file)
        .ok_or_else(|| Error::NoSeries { path: path.to_owned(), reason: NoSeriesReason::NoMembers })
}

#[derive(Debug)]
pub struct Snapshot {
    pub series: SeriesRef,
    pub base: String,
    pub manual_requested: bool,
    pub lock: LockState,
    pub waiters: Vec<Waiter>,
}

/// Lightweight enough for Explorer. Never probe or hash workbook files.
pub fn snapshot(path: &Path) -> Result<Snapshot, Error> {
    let series = SeriesRef::resolve(path)?;
    let base = latest(&series, path)?;
    let manual = series.manual_path();
    let manual_requested = SeriesLock::is_held(&manual).map_err(Error::io("check", manual))?;
    let lock = lock_state(&series)?;
    let waiters = waiters(&series);
    Ok(Snapshot { series, base, manual_requested, lock, waiters })
}

/// Observe the latest confirmed name at admission. No editing turn is
/// reserved after this returns. A fresh read and run guards are required.
/// The notices name edits the person saved that are not in that version.
pub fn wait(
    path: &Path,
    timeout: Duration,
    label: Option<&str>,
    message: &EditMessage,
) -> Result<(String, Vec<Notice>), Error> {
    let series = SeriesRef::pinned(path)?;
    let started = Instant::now();
    let Some(_lock) =
        SeriesLock::writer(&series, timeout, label, message).map_err(Error::io("lock", series.lock_path()))?
    else {
        let holder = SeriesLock::is_held(&series.lock_path())
            .unwrap_or(false)
            .then(|| HolderRecord::read(&series.holder_path()))
            .flatten()
            .map(Box::new);
        return Err(Error::Locked { series: Some(path.to_owned()), waited: started.elapsed(), holder });
    };
    let unpublished = series.unpublished_edits().map_err(Error::io("read", series.ledger_path()))?;
    Ok((latest(&series, path)?, unpublished_notices(&unpublished).collect()))
}
