//! The `run` sequence around the child: [`begin`] takes the lock and
//! checks, the caller runs the child, [`Prepared::finish`] publishes and
//! releases.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::digest::Digest;
use crate::error::{ChildFailure, Error, NoSeriesReason, PublishBlock, PublishedEdit};
use crate::ledger::{self, Entry, HeldBy, Line, Outcome, Refusal, Refused, RefusedOutcome, millis};
use crate::lock::{HolderFile, HolderRecord, SeriesLock};
use crate::series::{SeriesRef, Version};
use crate::stamp::Stamp;
use crate::{Notice, duplicates_of, open_members, unrecorded_newest};

/// A writer supplies the intended edit before attempting the lock.
#[derive(Debug, Clone)]
pub struct EditMessage(String);

impl std::str::FromStr for EditMessage {
    type Err = &'static str;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let text = text.trim();
        if text.is_empty() || text.contains(['\n', '\r', '\u{85}', '\u{2028}', '\u{2029}']) {
            return Err("describe the intended edit in one nonblank line");
        }
        Ok(Self(text.to_owned()))
    }
}

#[derive(Debug, Clone)]
pub struct Request {
    /// Any version of the series.
    pub series: PathBuf,
    /// The version the caller planned against.
    pub expect_base: Option<String>,
    /// The base the caller chose to settle `ambiguous_latest`.
    pub base: Option<String>,
    pub wait: Duration,
    pub holder: Option<String>,
    pub message: EditMessage,
    /// When xllock started; the ledger's `overheadMs` counts from it.
    pub started: Instant,
}

/// A run whose checks passed: the lock is held, the holder record is
/// written, and the staging folder exists. Dropping it without
/// [`Prepared::finish`] releases the lock and records nothing.
#[derive(Debug)]
pub struct Prepared {
    series: SeriesRef,
    record: HolderRecord,
    base_digest: Digest,
    /// The output's stamp.
    next: Stamp,
    started: Instant,
    waited: Duration,
    notices: Vec<Notice>,
    // Dropped in this order: the record goes before the lock is released.
    holder_file: HolderFile,
    lock: SeriesLock,
}

/// A run whose child exited zero and whose base is unchanged.
#[derive(Debug)]
pub struct Finished {
    pub series: SeriesRef,
    pub record: HolderRecord,
    pub base_digest: Digest,
    pub publication: Publication,
    pub waited: Duration,
    pub notices: Vec<Notice>,
}

/// How the child ended, as the caller saw it.
#[derive(Debug)]
pub struct ChildEnd {
    /// Its exit code, or why it could not be started.
    pub exit: Result<i32, std::io::Error>,
    /// From starting the child to its exit, or to the failure to start it.
    pub child: Duration,
    /// Processes it started that were still running when the caller
    /// stopped waiting for them. Any blocks publishing.
    pub still_running: Vec<u32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Publication {
    /// The staged output was moved to the output name.
    Published { digest: Digest },
    /// The child saved nothing.
    NoOutput,
}

fn file_name(arg: &str) -> &str {
    Path::new(arg).file_name().and_then(|f| f.to_str()).unwrap_or(arg)
}

fn same_name(a: &str, b: &str) -> bool {
    a.to_lowercase() == b.to_lowercase()
}

/// Only attribute current member names to published runs. A failed run
/// can reserve the same output name a later writer actually publishes.
/// A missing endpoint or unreadable history must never mask `base_moved`.
fn publications_since(path: &Path, members: &[Version], expected: &str, base: &Version) -> Vec<PublishedEdit> {
    let Some(start) = members.iter().position(|m| same_name(&m.file, expected)) else {
        return Vec::new();
    };
    if !base.is_after(&members[start]) {
        return Vec::new();
    }
    let mut published: std::collections::HashMap<_, _> = ledger::read(path)
        .unwrap_or_default()
        .into_iter()
        .filter_map(|line| match line {
            Line::Run(e) if e.outcome == Outcome::Published => Some((e.output.to_lowercase(), e)),
            _ => None,
        })
        .collect();
    members[start + 1..]
        .iter()
        .take_while(|m| !m.is_after(base))
        .filter_map(|m| published.remove(&m.file.to_lowercase()))
        .map(|e| PublishedEdit { base: e.base, output: e.output, holder: e.holder, message: e.message })
        .collect()
}

/// Appends a refusal to the ledger. A ledger that cannot be written does not
/// change the refusal, so the failure is dropped; the refusal is what the
/// caller acts on.
fn record_refusal(series: &SeriesRef, request: &Request, waited: Duration, refused: Refused) {
    let line = Line::Refused(Refusal {
        finished_at: jiff::Timestamp::now(),
        holder: request.holder.clone(),
        message: Some(request.message.0.clone()),
        pid: std::process::id(),
        outcome: RefusedOutcome::Refused,
        refused,
        waited_ms: millis(waited),
        overhead_ms: millis(request.started.elapsed().saturating_sub(waited)),
    });
    let _ = ledger::append(&series.ledger_path(), &line);
}

/// Steps 1-5 of `run`: lock, resolve, check the caller's expectation, refuse
/// while a member is open elsewhere, refuse an ambiguous latest. The local
/// time once the lock is held names the output and the run. Each refusal is
/// appended to the ledger; a `locked` one without the lock.
pub fn begin(request: Request) -> Result<Prepared, Error> {
    let series =
        SeriesRef::from_path(&request.series).map_err(|reason| Error::not_a_series(&request.series, reason))?;
    let chosen = request.base.as_deref().map(file_name);
    if let Some(chosen) = chosen
        && !(series.admits(chosen) && series.dir().join(chosen).is_file())
    {
        return Err(Error::InvalidBase { base: chosen.to_owned() });
    }

    let wait_started = Instant::now();
    let lock_path = series.lock_path();
    let Some(lock) = SeriesLock::acquire(&lock_path, request.wait).map_err(Error::io("lock", &lock_path))? else {
        let waited = wait_started.elapsed();
        let holder = HolderRecord::read(&series.holder_path());
        record_refusal(&series, &request, waited, Refused::Locked { held_by: holder.as_ref().map(HeldBy::from) });
        return Err(Error::Locked { waited, holder: holder.map(Box::new) });
    };
    let waited = wait_started.elapsed();
    let now = jiff::Zoned::now();

    let members = series.members().map_err(Error::io("list", series.dir()))?;
    let Some(newest) = members.last() else {
        return Err(Error::NoSeries { path: request.series, reason: NoSeriesReason::NoMembers });
    };
    let base = match chosen {
        Some(chosen) => members
            .iter()
            .find(|m| same_name(&m.file, chosen))
            .ok_or_else(|| Error::InvalidBase { base: chosen.to_owned() })?,
        None => newest,
    };
    // The output must be newer than every member, not only the base.
    let next = match Stamp::from_civil(now.datetime()) {
        Some(now) => Stamp::next_after(newest.stamp, now),
        None => newest.stamp.next_minute(),
    }
    .ok_or(Error::NoSeries { path: request.series.clone(), reason: NoSeriesReason::NoLaterStamp })?;
    let output = base.with_stamp(next);
    let run_id = format!("{}-{:03}-{}", now.strftime("%Y%m%d-%H%M%S"), now.millisecond(), std::process::id());
    let staged = series.staging_dir().join(&run_id).join(&output);
    let record = HolderRecord {
        label: request.holder.clone(),
        message: Some(request.message.0.clone()),
        pid: std::process::id(),
        run_id,
        started_at: now.timestamp(),
        base: base.file.clone(),
        output,
        staged,
    };
    let holder_path = series.holder_path();
    let holder_file = HolderFile::write(holder_path.clone(), &record).map_err(Error::io("write", holder_path))?;

    if let Some(expected) = request.expect_base.as_deref().map(file_name)
        && !same_name(expected, &base.file)
    {
        let publications = publications_since(&series.ledger_path(), &members, expected, base);
        record_refusal(&series, &request, waited, Refused::BaseMoved);
        return Err(Error::BaseMoved { expected: expected.to_owned(), base: base.file.clone(), publications });
    }

    let probed = open_members(series.dir(), &members)?;
    if !probed.open.is_empty() {
        record_refusal(&series, &request, waited, Refused::OpenElsewhere { open: probed.open.len() });
        return Err(Error::OpenElsewhere { open: probed.open });
    }

    let newest_path = series.dir().join(&newest.file);
    let newest_digest = Digest::of_file(&newest_path).map_err(Error::io("hash", &newest_path))?;
    if chosen.is_none() {
        let duplicates = duplicates_of(series.dir(), &members, &probed.sizes, newest_digest)?;
        if !duplicates.is_empty() {
            record_refusal(&series, &request, waited, Refused::AmbiguousLatest);
            return Err(Error::AmbiguousLatest { newest: newest.file.clone(), duplicates });
        }
    }
    let base_digest = if std::ptr::eq(base, newest) {
        newest_digest
    } else {
        let path = series.dir().join(&base.file);
        Digest::of_file(&path).map_err(Error::io("hash", &path))?
    };

    let ledger_path = series.ledger_path();
    let lines = ledger::read(&ledger_path).map_err(Error::io("read", &ledger_path))?;
    let notices = unrecorded_newest(&lines, &newest.file, newest_digest).into_iter().collect();

    let run_dir = record.staged.parent().expect("the staged output is inside its run folder");
    std::fs::create_dir_all(run_dir).map_err(Error::io("create", run_dir))?;

    let started = request.started;
    Ok(Prepared { series, record, base_digest, next, started, waited, notices, holder_file, lock })
}

impl Prepared {
    pub fn series(&self) -> &SeriesRef {
        &self.series
    }

    pub fn record(&self) -> &HolderRecord {
        &self.record
    }

    pub fn base_path(&self) -> PathBuf {
        self.series.dir().join(&self.record.base)
    }

    pub fn output_path(&self) -> PathBuf {
        self.series.dir().join(&self.record.output)
    }

    /// Where the child saves: `XLLOCK_OUTPUT`.
    pub fn staged_path(&self) -> &Path {
        &self.record.staged
    }

    /// Steps 7-8 of `run`: given how the child ended, publish the staged
    /// output only when the child exited zero, the base is unchanged, the
    /// output exists, and nothing the child started is still running; then
    /// append to the ledger and release the lock. A staged output that is
    /// not published stays where it is.
    pub fn finish(self, child: ChildEnd) -> Result<Finished, Error> {
        let ChildEnd { exit: child, child: child_time, still_running } = child;
        let staged = self.record.staged.clone();
        let base = self.base_path();
        let output = self.output_path();
        let staged_exists = staged.is_file();
        // A staged output that a surviving process may still change is not
        // hashed: its digest would not describe what stays on disk.
        let staged_digest = (staged_exists && still_running.is_empty()).then(|| Digest::of_file(&staged));
        let output_sha256 = staged_digest.as_ref().and_then(|d| d.as_ref().ok().copied());
        let base_after = Digest::of_file(&base).ok();
        let base_changed = base_after != Some(self.base_digest);
        let exit_code = child.as_ref().ok().copied();

        let result = match child {
            Err(source) => Err(Error::ChildFailed {
                child: ChildFailure::NotStarted { source },
                staged: staged_exists.then(|| staged.clone()),
                base_changed,
            }),
            Ok(code) if code != 0 => Err(Error::ChildFailed {
                child: ChildFailure::Exited { code },
                staged: staged_exists.then(|| staged.clone()),
                base_changed,
            }),
            Ok(_) if base_changed => Err(Error::BaseModified {
                base: self.record.base.clone(),
                before: self.base_digest,
                after: base_after,
                staged: staged_exists.then(|| staged.clone()),
            }),
            Ok(_) if staged_exists && !still_running.is_empty() => Err(Error::PublishFailed {
                staged: staged.clone(),
                output: output.clone(),
                cause: PublishBlock::StillRunning { pids: still_running },
            }),
            Ok(_) => match staged_digest {
                None => Ok(Publication::NoOutput),
                // A file that cannot be read is held open by some program,
                // which would make the move fail too.
                Some(Err(source)) => Err(Error::PublishFailed {
                    staged: staged.clone(),
                    output: output.clone(),
                    cause: PublishBlock::Io(source),
                }),
                Some(Ok(digest)) => match renamore::rename_exclusive(&staged, &output) {
                    Ok(()) => Ok(Publication::Published { digest }),
                    Err(source) => Err(Error::PublishFailed {
                        staged: staged.clone(),
                        output: output.clone(),
                        cause: PublishBlock::Io(source),
                    }),
                },
            },
        };
        let outcome = match &result {
            Ok(Publication::Published { .. }) => Outcome::Published,
            Ok(Publication::NoOutput) => Outcome::NoOutput,
            Err(Error::BaseModified { .. }) => Outcome::BaseModified,
            Err(Error::PublishFailed { .. }) => Outcome::PublishFailed,
            Err(_) => Outcome::ChildFailed,
        };
        if result.is_ok() {
            // Only an empty run folder goes; anything the child left stays.
            let _ = std::fs::remove_dir(staged.parent().expect("inside its run folder"));
        }
        let entry = Line::Run(Entry {
            finished_at: jiff::Timestamp::now(),
            run_id: self.record.run_id.clone(),
            holder: self.record.label.clone(),
            message: self.record.message.clone(),
            pid: self.record.pid,
            base: self.record.base.clone(),
            base_sha256: self.base_digest,
            output: self.record.output.clone(),
            outcome,
            output_sha256,
            child_exit_code: exit_code,
            waited_ms: Some(millis(self.waited)),
            child_ms: Some(millis(child_time)),
            overhead_ms: Some(millis(self.started.elapsed().saturating_sub(self.waited + child_time))),
        });
        let ledger_path = self.series.ledger_path();
        let recorded = ledger::append(&ledger_path, &entry);

        // Someone outside xllock (usually the person) may have saved a
        // later version while the child ran; the published output is then
        // not the newest, and the caller should know.
        let newer: Vec<String> = match &result {
            Ok(Publication::Published { .. }) => self
                .series
                .members()
                .unwrap_or_default()
                .into_iter()
                .filter(|m| m.stamp > self.next)
                .map(|m| m.file)
                .collect(),
            _ => Vec::new(),
        };
        let Self { series, record, base_digest, waited, mut notices, holder_file, lock, .. } = self;
        drop(holder_file);
        drop(lock);

        let publication = result?;
        if !newer.is_empty() {
            notices.push(Notice {
                code: "newer_version_exists",
                message: format!(
                    "{} was published, but {} was saved meanwhile and is newer",
                    record.output,
                    newer.join(", ")
                ),
            });
        }
        if let Err(e) = recorded {
            notices.push(Notice {
                code: "ledger_not_written",
                message: format!("could not append to {}: {e}", ledger_path.display()),
            });
        }
        Ok(Finished { series, record, base_digest, publication, waited, notices })
    }
}
