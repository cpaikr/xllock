//! `status`: the series as it stands, without taking the lock for longer
//! than an instant.

use std::path::{Path, PathBuf};

use crate::digest::Digest;
use crate::error::{Error, NoSeriesReason};
use crate::ledger::{self, Entry};
use crate::lock::{HolderRecord, SeriesLock};
use crate::series::{SeriesRef, Version};
use crate::{Notice, duplicates_of, open_members, unrecorded_newest};

/// How many of the newest ledger entries `status` reports.
pub const LEDGER_TAIL: usize = 10;

#[derive(Debug)]
pub struct Status {
    pub series: SeriesRef,
    /// Oldest first.
    pub members: Vec<Version>,
    pub lock: LockState,
    pub open: Vec<crate::error::OpenMember>,
    /// Older members byte-identical to the newest one.
    pub duplicates_of_newest: Vec<String>,
    /// Staged outputs of this series that no running run owns.
    pub staged: Vec<PathBuf>,
    /// The last [`LEDGER_TAIL`] entries, oldest first.
    pub ledger: Vec<Entry>,
    pub notices: Vec<Notice>,
}

impl Status {
    pub fn newest(&self) -> &Version {
        self.members.last().expect("a status has at least one member")
    }
}

#[derive(Debug)]
pub enum LockState {
    Free,
    /// `holder` is `None` when the record is not written yet or unreadable.
    Held {
        holder: Option<HolderRecord>,
    },
}

pub fn status(path: &Path) -> Result<Status, Error> {
    let series = SeriesRef::from_path(path)
        .map_err(|reason| Error::NoSeries { path: path.to_path_buf(), reason: reason.into() })?;
    let members = series.members().map_err(Error::io("list", series.dir()))?;
    let Some((newest, older)) = members.split_last() else {
        return Err(Error::NoSeries { path: path.to_path_buf(), reason: NoSeriesReason::NoMembers });
    };
    let lock_path = series.lock_path();
    let lock = if SeriesLock::is_held(&lock_path).map_err(Error::io("check", &lock_path))? {
        LockState::Held { holder: HolderRecord::read(&series.holder_path()) }
    } else {
        LockState::Free
    };
    let open = open_members(series.dir(), &members)?;
    let newest_path = series.dir().join(&newest.file);
    // A newest member held open without read sharing cannot be hashed:
    // neither the copy check nor the ledger check can be made.
    let newest_digest = match Digest::of_file(&newest_path) {
        Ok(digest) => Some(digest),
        Err(e) if crate::held_open(&e) => None,
        Err(e) => return Err(Error::io("hash", newest_path)(e)),
    };
    let duplicates_of_newest = match newest_digest {
        Some(digest) => duplicates_of(series.dir(), newest, digest, older)?,
        None => Vec::new(),
    };
    let running = match &lock {
        LockState::Held { holder: Some(h) } => Some(h.run_id.as_str()),
        _ => None,
    };
    let staged = leftover_staged(&series, running)?;
    let ledger_path = series.ledger_path();
    let mut entries = ledger::read(&ledger_path).map_err(Error::io("read", &ledger_path))?;
    let notices = newest_digest.and_then(|d| unrecorded_newest(&entries, &newest.file, d)).into_iter().collect();
    let ledger = entries.split_off(entries.len().saturating_sub(LEDGER_TAIL));
    Ok(Status { series, members, lock, open, duplicates_of_newest, staged, ledger, notices })
}

/// Member-named files under `.xllock/staging/*/`, except in the folder of
/// the run that holds the lock now.
fn leftover_staged(series: &SeriesRef, running: Option<&str>) -> Result<Vec<PathBuf>, Error> {
    let staging = series.staging_dir();
    let runs = match std::fs::read_dir(&staging) {
        Ok(runs) => runs,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(Error::io("list", staging)(e)),
    };
    let mut out = Vec::new();
    for run in runs {
        let run = run.map_err(Error::io("list", &staging))?;
        if !run.file_type().map_err(Error::io("list", &staging))?.is_dir()
            || running.is_some_and(|id| run.file_name() == id)
        {
            continue;
        }
        let dir = run.path();
        for file in std::fs::read_dir(&dir).map_err(Error::io("list", &dir))? {
            let file = file.map_err(Error::io("list", &dir))?;
            if file.file_name().to_str().is_some_and(|name| series.admits(name)) {
                out.push(file.path());
            }
        }
    }
    out.sort();
    Ok(out)
}
