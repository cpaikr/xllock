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
    let series = SeriesRef::from_path(path).map_err(|reason| Error::not_a_series(path, reason))?;
    let members = series.members().map_err(Error::io("list", series.dir()))?;
    let Some((newest, older)) = members.split_last() else {
        return Err(Error::NoSeries { path: path.to_path_buf(), reason: NoSeriesReason::NoMembers });
    };
    let before = lock_state(&series)?;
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
    // A run that holds the lock before or after the scan owns its staged
    // folder, so one that starts or finishes mid-scan is not listed as a
    // leftover. The later reading is the one reported.
    let mut staged = leftover_staged(&series)?;
    let lock = lock_state(&series)?;
    let mut owner_unknown = false;
    for state in [&before, &lock] {
        match state {
            LockState::Held { holder: Some(h) } => {
                staged.retain(|p| p.parent().and_then(|d| d.file_name()).is_none_or(|run| run != h.run_id.as_str()));
            }
            LockState::Held { holder: None } => owner_unknown = true,
            LockState::Free => {}
        }
    }
    let ledger_path = series.ledger_path();
    let mut entries = ledger::read(&ledger_path).map_err(Error::io("read", &ledger_path))?;
    let mut notices: Vec<Notice> =
        newest_digest.and_then(|d| unrecorded_newest(&entries, &newest.file, d)).into_iter().collect();
    // A run holds the lock but its record could not be read, so which
    // staged folder is its own is unknown: none is called a leftover.
    if owner_unknown && !staged.is_empty() {
        staged.clear();
        notices.push(Notice {
            code: "staged_not_listed",
            message: "a run holds the lock but its holder record could not be read, so staged outputs are not \
                      listed; run status again"
                .to_owned(),
        });
    }
    let ledger = entries.split_off(entries.len().saturating_sub(LEDGER_TAIL));
    Ok(Status { series, members, lock, open, duplicates_of_newest, staged, ledger, notices })
}

fn lock_state(series: &SeriesRef) -> Result<LockState, Error> {
    let lock_path = series.lock_path();
    Ok(if SeriesLock::is_held(&lock_path).map_err(Error::io("check", &lock_path))? {
        LockState::Held { holder: HolderRecord::read(&series.holder_path()) }
    } else {
        LockState::Free
    })
}

fn not_found(e: &std::io::Error) -> bool {
    e.kind() == std::io::ErrorKind::NotFound
}

/// Member-named regular files under `.xllock/staging/*/`. A run folder that
/// disappears during the scan (a run published and removed it) is skipped.
fn leftover_staged(series: &SeriesRef) -> Result<Vec<PathBuf>, Error> {
    let staging = series.staging_dir();
    let runs = match std::fs::read_dir(&staging) {
        Ok(runs) => runs,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(Error::io("list", staging)(e)),
    };
    let mut out = Vec::new();
    for run in runs {
        let run = run.map_err(Error::io("list", &staging))?;
        if !run.file_type().map_err(Error::io("list", &staging))?.is_dir() {
            continue;
        }
        let dir = run.path();
        let files = match std::fs::read_dir(&dir) {
            Ok(files) => files,
            Err(e) if not_found(&e) => continue,
            Err(e) => return Err(Error::io("list", dir)(e)),
        };
        for file in files {
            let file = match file {
                Ok(file) => file,
                Err(e) if not_found(&e) => break,
                Err(e) => return Err(Error::io("list", dir)(e)),
            };
            let is_file = match file.file_type() {
                Ok(kind) => kind.is_file(),
                Err(e) if not_found(&e) => continue,
                Err(e) => return Err(Error::io("list", file.path())(e)),
            };
            if is_file && file.file_name().to_str().is_some_and(|name| series.admits(name)) {
                out.push(file.path());
            }
        }
    }
    out.sort();
    Ok(out)
}
