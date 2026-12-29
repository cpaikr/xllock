//! The `run` sequence around the child: [`begin`] takes the lock and
//! checks, the caller runs the child, [`Prepared::finish`] publishes and
//! releases.

use std::fs::{File, OpenOptions};
use std::os::windows::fs::OpenOptionsExt as _;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::digest::Digest;
use crate::error::{ChildFailure, Error, NoSeriesReason, OpenMember, PublishBlock, PublishedEdit};
use crate::indicator::Editor;
use crate::ledger::{self, Entry, HeldBy, Line, Outcome, Refusal, Refused, RefusedOutcome, millis};
use crate::lock::{HolderFile, HolderRecord, SeriesLock};
use crate::series::{SeriesRef, Version};
use crate::stamp::Stamp;
use crate::{Notice, duplicates_of, open_members, unpublished_notices, unrecorded_newest};

/// A writer supplies the intended edit before attempting the lock.
#[derive(Debug, Clone)]
pub struct EditMessage(pub(crate) String);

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
    pub expect_digest: Option<Digest>,
    /// The base the caller chose to settle `ambiguous_latest`.
    pub base: Option<String>,
    /// Run ids of unpublished edits this run accounts for.
    pub resolves: Vec<String>,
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
    members: Vec<Version>,
    modified: Vec<std::time::SystemTime>,
    started: Instant,
    waited: Duration,
    notices: Vec<Notice>,
    /// The unpublished edits this run accounts for, each with its working
    /// copy's digest when the run checked that it was closed.
    resolves: Vec<(ledger::UnpublishedEdit, Digest)>,
    editor: Editor,
    /// Checkpoints attempted so far; names the next checkpoint's folder.
    checkpoints: u32,
    // Both signs of activity go before the lock is released.
    indicator: Option<File>,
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
pub fn begin(request: &Request) -> Result<Prepared, Error> {
    let series = SeriesRef::pinned(&request.series)?;
    let chosen = request.base.as_deref().map(file_name);
    if let Some(chosen) = chosen
        && !(series.admits(chosen) && series.dir().join(chosen).is_file())
    {
        return Err(Error::InvalidBase { base: chosen.to_owned() });
    }

    let wait_started = Instant::now();
    let lock_path = series.lock_path();
    let Some(lock) = SeriesLock::writer(&series, request.wait, request.holder.as_deref(), &request.message)
        .map_err(Error::io("lock", &lock_path))?
    else {
        let waited = wait_started.elapsed();
        let holder = SeriesLock::is_held(&lock_path)
            .unwrap_or(false)
            .then(|| HolderRecord::read(&series.holder_path()))
            .flatten();
        record_refusal(&series, request, waited, Refused::Locked { held_by: holder.as_ref().map(HeldBy::from) });
        return Err(Error::Locked { series: Some(request.series.clone()), waited, holder: holder.map(Box::new) });
    };
    prepare(series, request, lock, wait_started.elapsed(), Editor::Cli)
}

/// A process-scoped request, independent of the current writer. The
/// launcher can disconnect at any point without leaving a queue entry.
pub struct Manual {
    series: SeriesRef,
    request: Request,
    _reservation: SeriesLock,
}

impl Manual {
    pub fn reserve(path: &Path) -> Result<Self, Error> {
        let series = SeriesRef::pinned(path)?;
        let request = Request {
            series: path.to_owned(),
            expect_base: None,
            expect_digest: None,
            base: None,
            resolves: Vec::new(),
            wait: Duration::ZERO,
            holder: Some("Explorer".into()),
            message: EditMessage("사용자가 Excel에서 직접 편집 중".into()),
            started: Instant::now(),
        };
        let manual = series.manual_path();
        let reservation =
            SeriesLock::acquire(&manual, crate::lock::POLL).map_err(Error::io("reserve", &manual))?.ok_or_else(
                || Error::Locked { series: Some(path.to_owned()), waited: request.started.elapsed(), holder: None },
            )?;
        Ok(Self { series, request, _reservation: reservation })
    }

    pub fn try_begin(&self) -> Result<Prepared, Error> {
        let path = self.series.lock_path();
        let lock = SeriesLock::acquire(&path, Duration::ZERO).map_err(Error::io("lock", &path))?.ok_or_else(|| {
            Error::Locked {
                series: Some(self.request.series.clone()),
                waited: self.request.started.elapsed(),
                holder: HolderRecord::read(&self.series.holder_path()).map(Box::new),
            }
        })?;
        prepare(self.series.clone(), &self.request, lock, self.request.started.elapsed(), Editor::Explorer)
    }
}

fn prepare(
    series: SeriesRef,
    request: &Request,
    lock: SeriesLock,
    waited: Duration,
    editor: Editor,
) -> Result<Prepared, Error> {
    let chosen = request.base.as_deref().map(file_name);
    let now = jiff::ZonedDateTime::now();

    let members = series.members()?;
    let Some(newest) = members.last() else {
        return Err(Error::NoSeries { path: request.series.clone(), reason: NoSeriesReason::NoMembers });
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
        manual: matches!(editor, Editor::Explorer),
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
        record_refusal(&series, request, waited, Refused::BaseMoved);
        return Err(Error::BaseMoved {
            expected: expected.to_owned(),
            base: base.file.clone(),
            changed_bytes: false,
            publications,
        });
    }

    let probed = open_members(series.dir(), &members)?;
    if !probed.open.is_empty() {
        record_refusal(&series, request, waited, Refused::OpenElsewhere { open: probed.open.len() });
        return Err(Error::OpenElsewhere { open: probed.open });
    }

    let modified = members
        .iter()
        .map(|m| {
            let path = series.dir().join(&m.file);
            path.metadata().and_then(|meta| meta.modified()).map_err(Error::io("stat", path))
        })
        .collect::<Result<_, _>>()?;
    let newest_path = series.dir().join(&newest.file);
    let newest_digest = Digest::of_file(&newest_path).map_err(Error::io("hash", &newest_path))?;
    if chosen.is_none() {
        let duplicates = duplicates_of(series.dir(), &members, &probed.sizes, newest_digest)?;
        if !duplicates.is_empty() {
            record_refusal(&series, request, waited, Refused::AmbiguousLatest);
            return Err(Error::AmbiguousLatest { newest: newest.file.clone(), duplicates });
        }
    }
    let base_digest = if std::ptr::eq(base, newest) {
        newest_digest
    } else {
        let path = series.dir().join(&base.file);
        Digest::of_file(&path).map_err(Error::io("hash", &path))?
    };

    if let Some(expected) = request.expect_base.as_deref().map(file_name)
        && request.expect_digest.is_some_and(|d| d != base_digest)
    {
        record_refusal(&series, request, waited, Refused::BaseMoved);
        return Err(Error::BaseMoved {
            expected: expected.to_owned(),
            base: base.file.clone(),
            changed_bytes: true,
            publications: Vec::new(),
        });
    }
    let ledger_path = series.ledger_path();
    let lines = series.history().map_err(Error::io("read", &ledger_path))?;
    let unpublished = series.unpublished_edits().map_err(Error::io("read", &ledger_path))?;
    if let Some(unknown) = request.resolves.iter().find(|id| !unpublished.iter().any(|e| e.run_id == **id)) {
        return Err(Error::InvalidResolves { run_id: unknown.clone() });
    }
    // Excel can outlive the launcher. Settling a copy it may still save
    // would hide that save for good.
    let still_open: Vec<_> = unpublished
        .iter()
        .filter(|e| request.resolves.contains(&e.run_id) && crate::probe::open_elsewhere(&e.staged).unwrap_or(true))
        .map(|e| OpenMember { file: e.staged.display().to_string(), owner: crate::probe::owner(&e.staged) })
        .collect();
    if !still_open.is_empty() {
        record_refusal(&series, request, waited, Refused::OpenElsewhere { open: still_open.len() });
        return Err(Error::OpenElsewhere { open: still_open });
    }
    let (resolving, unpublished): (Vec<_>, Vec<_>) =
        unpublished.into_iter().partition(|e| request.resolves.contains(&e.run_id));
    // The run accounts for the copies as they are now; a later save is new.
    let resolves = resolving
        .into_iter()
        .map(|e| match Digest::of_file(&e.staged) {
            Ok(digest) => Ok((e, digest)),
            Err(source) => Err(Error::io("hash", &e.staged)(source)),
        })
        .collect::<Result<Vec<_>, _>>()?;
    let notices = unrecorded_newest(&lines, &newest.file, newest_digest)
        .into_iter()
        .chain(unpublished_notices(&unpublished))
        .collect();

    let run_dir = record.staged.parent().expect("the staged output is inside its run folder");
    std::fs::create_dir_all(series.staging_dir()).map_err(Error::io("create", run_dir))?;
    std::fs::create_dir(run_dir).map_err(Error::io("create", run_dir))?;

    let started = request.started;
    let indicator = editor.show(&series, &record);
    Ok(Prepared {
        series,
        record,
        base_digest,
        members,
        modified,
        started,
        waited,
        notices,
        resolves,
        editor,
        checkpoints: 0,
        indicator,
        holder_file,
        lock,
    })
}

/// The stamp for a version saved now: the current minute, or the minute
/// after the newest member when that is not earlier.
fn next_stamp(newest: Stamp) -> Option<Stamp> {
    match Stamp::from_civil(jiff::ZonedDateTime::now().datetime()) {
        Some(now) => Stamp::next_after(newest, now),
        None => newest.next_minute(),
    }
}

// A concurrent status hash can briefly share a member. Retry only
// sharing violations, bounded across all members, never skip a failure.
fn protect(path: &Path, deadline: Instant) -> Result<File, PublishBlock> {
    loop {
        match OpenOptions::new().read(true).share_mode(0).open(path) {
            Ok(file) => return Ok(file),
            Err(e) if crate::held_open(&e) && Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(e) => return Err(PublishBlock::Conflict(format!("{} is open or unavailable: {e}", path.display()))),
        }
    }
}

impl Prepared {
    pub fn base_digest(&self) -> Digest {
        self.base_digest
    }

    /// Keep each member closed to editors from the last check through
    /// rename. Metadata also catches ordinary saves to older members
    /// completed between probes. A final list catches intervening names.
    fn protect_members(&self, deadline: Instant) -> Result<Vec<File>, PublishBlock> {
        let mut handles = Vec::with_capacity(self.members.len());
        for (member, modified) in self.members.iter().zip(&self.modified) {
            if member.file == self.record.base {
                continue; // already held since the base hash
            }
            let handle = protect(&self.series.dir().join(&member.file), deadline)?;
            let current = handle.metadata().and_then(|m| m.modified()).map_err(PublishBlock::Io)?;
            if current != *modified {
                return Err(PublishBlock::Conflict(format!("{} was saved during the edit", member.file)));
            }
            handles.push(handle);
        }
        if self.series.members().map_err(|e| PublishBlock::Conflict(e.message()))? != self.members {
            return Err(PublishBlock::Conflict("series membership changed during the edit".into()));
        }
        Ok(handles)
    }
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
    /// append to the ledger and release the lock. Keep failed outputs.
    /// A verified unchanged copy may be discarded before unlocking.
    pub fn finish(mut self, child: ChildEnd) -> Result<Finished, Error> {
        let changed = self.drop_changed_resolutions();
        let staged = self.record.staged.clone();
        let run_id = self.record.run_id.clone();
        let attempt = self.publish(&staged, &run_id, child, true);
        // A failed spawn may have left an empty directory. A surviving
        // writer may still need its destination, so leave uncertain exits alone.
        if matches!(attempt.result, Err(Error::ChildFailed { child: ChildFailure::NotStarted { .. }, .. })) {
            let _ = std::fs::remove_dir(self.series.staging_dir().join(&run_id));
        }
        if let Some(pending) = self.pending_checkpoint_dir() {
            let _ = std::fs::remove_dir(pending); // only when the launcher left it empty
        }
        let notices = self.notices_for(&attempt);
        let Self { series, record, base_digest, waited, notices: mut kept, indicator, holder_file, lock, .. } = self;
        drop(indicator);
        drop(holder_file);
        drop(lock);
        let publication = attempt.result?;
        kept.extend(notices);
        kept.extend(unpublished_notices(&changed));
        Ok(Finished { series, record, base_digest, publication, waited, notices: kept })
    }

    /// The launcher confirmed an unchanged close. Never publish if its
    /// observation is stale. Preserve and report any late save instead.
    pub fn unchanged(self, edited: Duration) -> Vec<Notice> {
        if crate::cleanup::discard_current(self.staged_path(), &self.base_path(), self.base_digest) {
            return vec![];
        }
        let path = self.staged_path().to_owned();
        let mut notices = self.abandon(edited);
        notices.push(Notice {
            code: "staging_unverified",
            message: format!("Could not confirm the unchanged copy at {}. Check it before continuing.", path.display()),
        });
        notices
    }

    /// Ends an Explorer edit whose close the launcher never confirmed, and
    /// releases the lock. Publishes nothing. A working copy that differs
    /// from the base, cannot be read, or is still open in Excel (and may
    /// yet be saved) is recorded so that later writers hear of it.
    pub fn abandon(self, edited: Duration) -> Vec<Notice> {
        let staged = self.staged_path();
        // Probe first: a save and close after the hash would go unseen.
        let open = crate::probe::open_elsewhere(staged).unwrap_or(true);
        let digest = Digest::of_file(staged).ok();
        let left = staged.is_file() && (open || digest != Some(self.base_digest));
        if !left {
            return Vec::new();
        }
        let mut entry = self.entry(&self.record.run_id, Outcome::Abandoned, edited);
        entry.output_sha256 = digest;
        entry.unpublished_edit = self.staged_name();
        ledger::append(&self.series.ledger_path(), &Line::Run(entry))
            .err()
            .map(|e| self.ledger_notice(&e))
            .into_iter()
            .collect()
    }

    /// Stops resolving an unpublished edit whose working copy was opened or
    /// saved while the child ran, and returns those edits: this run never
    /// saw that save, so the warning about it stays.
    fn drop_changed_resolutions(&mut self) -> Vec<ledger::UnpublishedEdit> {
        let (kept, changed) = std::mem::take(&mut self.resolves).into_iter().partition(|(e, digest)| {
            // A deleted copy is settled anyway. Probe first: a save and
            // close after the hash would go unseen.
            !e.staged.is_file()
                || (!crate::probe::open_elsewhere(&e.staged).unwrap_or(true)
                    && Digest::of_file(&e.staged).is_ok_and(|now| now == *digest))
        });
        self.resolves = kept;
        changed.into_iter().map(|(e, _)| e).collect::<Vec<_>>()
    }

    fn staged_name(&self) -> Option<String> {
        Some(self.record.staged.file_name()?.to_str()?.to_owned())
    }

    /// A ledger line for the current base and output, less what the staged
    /// file and child say.
    fn entry(&self, run_id: &str, outcome: Outcome, child_time: Duration) -> Entry {
        Entry {
            finished_at: jiff::Timestamp::now(),
            run_id: run_id.to_owned(),
            holder: self.record.label.clone(),
            message: self.record.message.clone(),
            pid: self.record.pid,
            base: self.record.base.clone(),
            base_sha256: self.base_digest,
            output: self.record.output.clone(),
            outcome,
            output_sha256: None,
            child_exit_code: None,
            waited_ms: Some(millis(self.waited)),
            child_ms: Some(millis(child_time)),
            overhead_ms: Some(millis(self.started.elapsed().saturating_sub(self.waited + child_time))),
            unpublished_edit: None,
            resolves: self.resolves.iter().map(|(e, _)| e.run_id.clone()).collect(),
        }
    }

    fn ledger_notice(&self, e: &std::io::Error) -> Notice {
        Notice {
            code: "ledger_not_written",
            message: format!("could not append to {}: {e}", self.series.ledger_path().display()),
        }
    }

    /// Where the launcher copies the saved working copy before asking for
    /// the next checkpoint: a fresh folder beside the run's own, so a copy
    /// that is not published is never replaced and `status` lists it.
    pub fn checkpoint_path(&self) -> PathBuf {
        let name = self.record.staged.file_name().expect("the staged output has a file name");
        self.series.staging_dir().join(self.checkpoint_run_id()).join(name)
    }

    fn checkpoint_run_id(&self) -> String {
        format!("{}-{}", self.record.run_id, self.checkpoints + 1)
    }

    fn pending_checkpoint_dir(&self) -> Option<PathBuf> {
        self.checkpoint_path().parent().map(Path::to_path_buf)
    }

    /// Creates the folder [`Self::checkpoint_path`] names.
    pub fn prepare_checkpoint(&self) -> Result<PathBuf, Error> {
        let path = self.checkpoint_path();
        let dir = path.parent().expect("inside its checkpoint folder");
        match std::fs::create_dir(dir) {
            Ok(()) => Ok(path),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists && dir.is_dir() => Ok(path),
            Err(e) => Err(Error::io("create", dir)(e)),
        }
    }

    /// Publishes the copy at [`Self::checkpoint_path`] as the next version
    /// with the same checks and ledger line as [`Self::finish`], keeping
    /// both locks. On success the published version becomes the base of
    /// the continuing edit: its digest, the member list, the next output
    /// name, the holder record and the indicator all move on. A copy equal
    /// to the base publishes nothing. A refused copy stays in staging and
    /// the base does not move. Either way the next checkpoint uses a new
    /// folder.
    pub fn checkpoint(&mut self, since: Duration) -> Result<Checkpointed, Error> {
        let copy = self.checkpoint_path();
        let run_id = self.checkpoint_run_id();
        self.checkpoints += 1;
        // Name the version for when it was saved, after every member.
        let newest = self.members.last().expect("a series has members");
        let next = next_stamp(newest.stamp)
            .ok_or_else(|| Error::NoSeries { path: self.base_path(), reason: NoSeriesReason::NoLaterStamp })?;
        let base = self.members.iter().find(|m| m.file == self.record.base).unwrap_or(newest);
        self.retarget(base.with_stamp(next));
        let child = ChildEnd { exit: Ok(0), child: since, still_running: vec![] };
        let attempt = self.publish(&copy, &run_id, child, false);
        let notices = self.notices_for(&attempt);
        let publication = attempt.result?;
        if let Publication::Published { digest } = publication {
            self.rebase(digest);
        }
        Ok(Checkpointed { publication, notices })
    }

    /// Moves the base to the version just published. Keep the members as
    /// they were plus that version: one that appeared from elsewhere still
    /// blocks the next publication, as it would have blocked this one.
    /// Never fails after a publication: anything it cannot establish makes
    /// the next publication fail closed instead.
    fn rebase(&mut self, digest: Digest) {
        let published = self.record.output.clone();
        let version = Version::parse(&published).expect("the output name is a stamped member name");
        // A failed stat stores a time no save produces, so the next
        // publication refuses instead of trusting this version unchecked.
        let modified = self
            .series
            .dir()
            .join(&published)
            .metadata()
            .and_then(|meta| meta.modified())
            .unwrap_or(std::time::SystemTime::UNIX_EPOCH);
        self.members.push(version.clone());
        self.modified.push(modified);
        self.base_digest = digest;
        self.record.base = published;
        // Ledger timings restart: the wait and overhead so far are recorded.
        self.started = Instant::now();
        self.waited = Duration::ZERO;
        // At the last representable stamp the output keeps the published
        // name, whose exclusive move then fails.
        if let Some(next) = next_stamp(version.stamp) {
            self.retarget(version.with_stamp(next));
        } else {
            let _ = self.holder_file.rewrite(&self.record);
        }
    }

    /// Points the holder record and indicator at a new output name. Both
    /// are advisory; a failure to rewrite either never blocks the edit.
    fn retarget(&mut self, output: String) {
        if output == self.record.output {
            return;
        }
        self.record.output = output;
        let _ = self.holder_file.rewrite(&self.record);
        // The old indicator goes first: a new name never replaces a file.
        self.indicator = None;
        self.indicator = self.editor.show(&self.series, &self.record);
    }

    /// One publication attempt of `staged` to the current output name,
    /// recorded in the ledger under `run_id`. The locks stay held. `last`
    /// is false for a checkpoint, after which the edit continues.
    fn publish(&self, staged: &Path, run_id: &str, child: ChildEnd, last: bool) -> Attempt {
        const SHARE_DELETE: u32 = 4;
        let ChildEnd { exit: child, child: child_time, still_running } = child;
        let staged = staged.to_path_buf();
        let base = self.base_path();
        let output = self.output_path();
        let staged_exists = staged.is_file();
        // A staged output that a surviving process may still change is not
        // hashed: its digest would not describe what stays on disk.
        // Allow rename, but exclude writes during the staged hash and move.
        let staged_file = (staged_exists && still_running.is_empty())
            .then(|| OpenOptions::new().read(true).share_mode(SHARE_DELETE).open(&staged));
        let staged_digest = staged_file.as_ref().map(|file| match file {
            Ok(file) if file.metadata().is_ok_and(|meta| meta.len() == 0) => {
                Err(std::io::Error::other("the staged file is empty"))
            }
            Ok(file) => Digest::of_reader(file),
            Err(e) => Err(std::io::Error::other(e.to_string())),
        });
        let output_sha256 = staged_digest.as_ref().and_then(|d| d.as_ref().ok().copied());
        let deadline = Instant::now() + Duration::from_millis(200);
        let guarded = (output_sha256.is_some() && matches!(child, Ok(0))).then(|| protect(&base, deadline));
        let base_after = match &guarded {
            Some(Ok(handle)) => Digest::of_reader(handle).ok(),
            _ => Digest::of_file(&base).ok(),
        };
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
                Some(Ok(digest)) if digest == self.base_digest => Ok(Publication::NoOutput),
                Some(Ok(digest)) => guarded
                    .expect("a successful child with a hashed output checks the base")
                    .and_then(|_base_handle| {
                        let _others = self.protect_members(deadline)?;
                        renamore::rename_exclusive(&staged, &output).map_err(PublishBlock::Io)?;
                        Ok(Publication::Published { digest })
                    })
                    .map_err(|cause| Error::PublishFailed { staged: staged.clone(), output: output.clone(), cause }),
            },
        };
        drop(staged_file);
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
        let mut entry = self.entry(run_id, outcome, child_time);
        entry.output_sha256 = output_sha256;
        entry.child_exit_code = exit_code;
        if last && self.record.manual && staged_exists && result.is_err() {
            entry.unpublished_edit = self.staged_name();
        }
        let entry = Line::Run(entry);
        let recorded = ledger::append(&self.series.ledger_path(), &entry);

        // Someone outside xllock (usually the person) may have saved a
        // later version while the child ran; the published output is then
        // not the newest, and the caller should know.
        let newer: Vec<String> = match &result {
            Ok(Publication::Published { .. }) => self
                .series
                .members()
                .unwrap_or_default()
                .into_iter()
                .filter(|m| m.file != self.record.output && !self.members.contains(m))
                .map(|m| m.file)
                .collect(),
            _ => Vec::new(),
        };
        Attempt { result, staged, output_sha256, newer, recorded }
    }

    fn notices_for(&self, attempt: &Attempt) -> Vec<Notice> {
        let mut notices = Vec::new();
        if matches!(attempt.result, Ok(Publication::NoOutput)) && attempt.output_sha256 == Some(self.base_digest) {
            let removed = attempt.recorded.is_ok()
                && crate::cleanup::discard_current(&attempt.staged, &self.base_path(), self.base_digest);
            notices.push(Notice {
                code: "unchanged_output",
                message: if removed {
                    "unchanged staging copy removed after verifying the base".into()
                } else {
                    format!("unchanged copy left at {}", attempt.staged.display())
                },
            });
        }
        if !attempt.newer.is_empty() {
            notices.push(Notice {
                code: "newer_version_exists",
                message: format!(
                    "{} was published, but {} appeared during publication. Compare the versions before continuing",
                    self.record.output,
                    attempt.newer.join(", ")
                ),
            });
        }
        if let Err(e) = &attempt.recorded {
            notices.push(self.ledger_notice(e));
        }
        notices
    }
}

/// One publication attempt, before the locks are released or moved on.
struct Attempt {
    result: Result<Publication, Error>,
    staged: PathBuf,
    output_sha256: Option<Digest>,
    newer: Vec<String>,
    recorded: std::io::Result<()>,
}

/// A checkpoint that passed the publication checks. Both locks are still
/// held and editing continues.
#[derive(Debug)]
pub struct Checkpointed {
    /// `NoOutput` when the copy equals the current base.
    pub publication: Publication,
    pub notices: Vec<Notice>,
}
