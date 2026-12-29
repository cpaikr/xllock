//! Staged drafts expire after fourteen days. Earlier removal requires an
//! independent, verified duplicate. Published versions are never candidates.
use std::collections::{HashMap, HashSet};
use std::fs::{self, File, OpenOptions};
use std::hash::{BuildHasher, RandomState};
use std::io;
use std::os::windows::fs::{MetadataExt as _, OpenOptionsExt as _};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

use crate::activity::{REPARSE_POINT, plain_directory};
use crate::audit::{self, Limits};
use crate::ledger::{Entry, Line, Outcome};
use crate::series::{SeriesRef, Version};
use crate::{Digest, Error, Notice, discard};
use serde::Serialize;

const WEEK: Duration = Duration::from_secs(7 * 86400);
const RETENTION: Duration = Duration::from_secs(14 * 86400);
const BUDGET: Duration = Duration::from_millis(50);
const OPEN_REPARSE_POINT: u32 = 0x0020_0000;
const BACKUP_SEMANTICS: u32 = 0x0200_0000;

fn old(t: SystemTime) -> bool {
    t.elapsed().is_ok_and(|age| age >= WEEK)
}

fn regular(path: &Path) -> io::Result<fs::Metadata> {
    let m = fs::symlink_metadata(path)?;
    if m.is_file() && m.file_attributes() & REPARSE_POINT == 0 {
        Ok(m)
    } else {
        Err(io::Error::other("not a regular file"))
    }
}

// Do not follow a junction into another tree. Deny delete sharing so the
// checked directory cannot be renamed out from under a subsequent open.
fn pin(dir: &Path) -> io::Result<File> {
    let f =
        OpenOptions::new().read(true).share_mode(3).custom_flags(BACKUP_SEMANTICS | OPEN_REPARSE_POINT).open(dir)?;
    let m = f.metadata()?;
    if !m.is_dir() || m.file_attributes() & REPARSE_POINT != 0 {
        return Err(io::Error::other("redirected directory"));
    }
    Ok(f)
}

fn local(folder: &Path) -> io::Result<()> {
    use std::path::{Component, Prefix};
    let Some(Component::Prefix(prefix)) = folder.components().next() else {
        return Err(io::Error::other("expected an absolute path"));
    };
    if !matches!(prefix.kind(), Prefix::Disk(letter) if xllock_file::fixed_drive(letter)) {
        return Err(io::Error::other("expected a local fixed drive"));
    }
    for dir in folder.ancestors() {
        if dir.file_name().is_some_and(|s| s.eq_ignore_ascii_case(".xllock")) {
            return Err(io::Error::other("expected a folder outside xllock state"));
        }
        plain_directory(dir)?;
    }
    Ok(())
}

fn pin_staging(folder: &Path) -> io::Result<[File; 3]> {
    local(folder)?;
    let state = folder.join(".xllock");
    Ok([pin(folder)?, pin(&state)?, pin(&state.join("staging"))?])
}

/// Called with the live session's locks, after a confirmed close or no-output result.
pub(crate) fn discard_current(staged: &Path, base: &Path, expected: Digest) -> bool {
    let (Some(run), Some(folder)) = (staged.parent(), base.parent()) else { return false };
    let Ok(_pins) = pin_staging(folder) else { return false };
    let Ok(guard) = pin(run) else { return false };
    if !single_copy(run, staged).unwrap_or(false) || !discard::duplicate(staged, base, expected).unwrap_or(false) {
        return false;
    }
    drop(guard);
    let _ = fs::remove_dir(run);
    true
}

fn single_copy(run: &Path, staged: &Path) -> io::Result<bool> {
    let mut contents = fs::read_dir(run)?;
    Ok(contents.next().transpose()?.is_some_and(|e| e.path() == staged) && contents.next().is_none())
}

#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Summary {
    count: usize,
    bytes: u64,
    review: usize,
    removed_bytes: u64,
    incomplete: bool,
}

impl Summary {
    fn add(&mut self, bytes: u64, due: bool) {
        self.count += 1;
        self.bytes = self.bytes.saturating_add(bytes);
        self.review += usize::from(due);
    }

    fn notice(&self, folder: &Path) -> Option<Notice> {
        (self.review > 0).then(|| Notice {
            code: "staging_review",
            message: format!(
                "Staging copies at least seven days old: {}. Inactive drafts may expire after 14 days. Review with xllock cleanup --root '{}'",
                self.review, folder.to_string_lossy().replace('\'', "''")
            ),
        })
    }
}

/// Read-only status uses the existing inactive-file list.
pub fn summary(paths: &[PathBuf]) -> Summary {
    let mut result = Summary::default();
    for path in paths {
        match regular(path) {
            Ok(m) => result.add(m.len(), m.modified().is_ok_and(old) && m.created().is_ok_and(old)),
            Err(_) => result.incomplete = true,
        }
    }
    result
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Item {
    path: PathBuf,
    bytes: u64,
    state: &'static str,
    reason: &'static str,
    survivor: Option<PathBuf>,
    review: bool,
    outcome: Option<Outcome>,
}

impl Item {
    fn protected(path: PathBuf, reason: &'static str) -> Self {
        Self { path, bytes: 0, state: "protected", reason, survivor: None, review: false, outcome: None }
    }
}

#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Report {
    items: Vec<Item>,
    eligible_bytes: u64,
    retained_bytes: u64,
    empty_directories: usize,
    removed_bytes: u64,
    pub incomplete: bool,
    #[serde(skip)]
    pub warnings: Vec<ExpiryWarning>,
    #[serde(skip)]
    pub issues: Vec<String>,
}

pub fn inspect(root: &Path, apply: bool, max_depth: usize) -> Result<Report, Error> {
    let root = std::path::absolute(root).map_err(Error::io("read", root))?;
    if local(&root).is_err() {
        return Err(Error::InvalidRoot { root });
    }
    let walk = audit::walk(&root, Limits { max_depth, deadline: None });
    let mut report = Report { issues: walk.scan_issues(max_depth), ..Report::default() };
    for folder in walk.folders {
        report.scan(&folder, apply, None);
    }
    if report.incomplete {
        report.issues.push("Some staging entries could not be inspected.".into());
    }
    report.incomplete = !report.issues.is_empty();
    report.items.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(report)
}

pub fn maintain(folder: &Path) -> (Summary, Option<Notice>, Vec<ExpiryWarning>) {
    let mut report = Report::default();
    let pass = Pass { deadline: Instant::now() + BUDGET, start: RandomState::new().hash_one(()) as usize };
    report.scan(folder, true, Some(pass));
    let mut summary =
        Summary { removed_bytes: report.removed_bytes, incomplete: report.incomplete, ..Summary::default() };
    for item in report.items {
        if item.state != "removed" && item.bytes > 0 && item.reason != "busy" {
            summary.add(item.bytes, item.review);
        }
    }
    let notice = summary.notice(folder).filter(|_| reminder_due(folder));
    (summary, notice, report.warnings)
}

// A missing reminder stamp can only repeat a notice. Only touch the
// timestamp of an ordinary zero-length file under an exclusive handle.
fn reminder_due(folder: &Path) -> bool {
    let Ok(_pins) = pin_staging(folder) else { return false };
    reminder_stamp(&folder.join(".xllock/staging-review"))
}

fn reminder_stamp(stamp: &Path) -> bool {
    if File::create_new(stamp).is_ok() {
        return true;
    }
    let Ok(file) = OpenOptions::new().write(true).share_mode(0).custom_flags(OPEN_REPARSE_POINT).open(stamp) else {
        return false;
    };
    file.metadata().is_ok_and(|m| {
        m.is_file() && m.len() == 0 && m.file_attributes() & REPARSE_POINT == 0 && m.modified().is_ok_and(old)
    }) && xllock_file::single_link(&file).unwrap_or(false)
        && file.set_modified(SystemTime::now()).is_ok()
}

fn expired(deadline: Option<Instant>) -> bool {
    deadline.is_some_and(|d| Instant::now() >= d)
}

#[derive(Clone, Copy)]
struct Pass {
    deadline: Instant,
    start: usize,
}

impl Report {
    fn scan(&mut self, folder: &Path, apply: bool, pass: Option<Pass>) {
        let staging = folder.join(".xllock").join("staging");
        let _pins = match pin_staging(folder) {
            Ok(pins) => pins,
            Err(e) => {
                self.incomplete |= e.kind() != io::ErrorKind::NotFound;
                return;
            }
        };
        let Ok(start) = marker(&folder.join(".xllock/staging-retention-v1"), apply) else {
            self.incomplete = true;
            return;
        };
        let grace = start.is_some_and(|t| elapsed(t, RETENTION));

        let Ok(entries) = fs::read_dir(staging) else {
            self.incomplete = true;
            return;
        };
        let mut runs = Vec::new();
        for entry in entries {
            match entry {
                Ok(entry) if entry.file_type().is_ok_and(|t| t.is_dir()) => runs.push(entry.path()),
                _ => self.incomplete = true,
            }
        }
        // Windows directory enumeration cannot resume across invocations.
        // Rotate the complete listing so even the last entry can go first.
        if let Some(pass) = &pass
            && !runs.is_empty()
        {
            let start = pass.start % runs.len();
            runs.rotate_left(start);
        }
        let mut scan = Scan { apply, deadline: None, grace, recent: HashMap::new(), warnings: &mut self.warnings };
        for (index, run) in runs.into_iter().enumerate() {
            if let Some(pass) = &pass {
                // Reserve one bounded attempt even after slow setup. Later
                // entries share the original deadline, never a per-run reset.
                if index == 0 {
                    scan.deadline = Some(Instant::now() + BUDGET);
                } else if Instant::now() >= pass.deadline {
                    self.incomplete = true;
                    break;
                } else {
                    scan.deadline = Some(pass.deadline);
                }
            }
            let mut item = Item::protected(run.clone(), "unreadable");
            if scan.inspect_run(folder, &run, &mut item).is_err() {
                self.incomplete = true;
            }
            if item.state == "removed" {
                self.removed_bytes = self.removed_bytes.saturating_add(item.bytes);
                let _ = fs::remove_dir(&run);
            } else {
                self.retained_bytes = self.retained_bytes.saturating_add(item.bytes);
                if item.state == "eligible" {
                    self.eligible_bytes = self.eligible_bytes.saturating_add(item.bytes);
                }
                if item.state == "empty" {
                    self.empty_directories += 1;
                }
            }
            self.items.push(item);
        }
    }
}

// A non-creating probe is sufficient for inventory. Before mutation we
// also pin grouping and take the actual writer lock, like a normal run.
// The shared gate lets a foreground writer queue instead of refusing it.
fn busy(series: &SeriesRef) -> io::Result<bool> {
    use crate::lock::SeriesLock;
    Ok(SeriesLock::is_held(&series.manual_path())? || SeriesLock::is_held(&series.lock_path())?)
}

fn elapsed(t: SystemTime, period: Duration) -> bool {
    t.elapsed().is_ok_and(|age| age >= period)
}

// Only the first successful maintenance in a folder starts its grace period.
// A preview must never create either kind of marker.
fn marker(path: &Path, create: bool) -> io::Result<Option<SystemTime>> {
    if create {
        match File::create_new(path) {
            Ok(_) => return Ok(None),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => (),
            Err(e) => return Err(e),
        }
    }
    let file = match OpenOptions::new().read(true).custom_flags(OPEN_REPARSE_POINT).open(path) {
        Ok(f) => f,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    let m = file.metadata()?;
    if !m.is_file() || m.len() != 0 || m.file_attributes() & REPARSE_POINT != 0 || !xllock_file::single_link(&file)? {
        return Err(io::Error::other("invalid staging marker"));
    }
    m.modified().map(Some)
}

#[derive(Debug, Clone)]
pub struct ExpiryWarning {
    pub path: PathBuf,
    folder: PathBuf,
    stamp: PathBuf,
}

impl ExpiryWarning {
    // A broken pipe must not start the countdown. Never backdate a warning
    // or reuse one that predates a subsequent save.
    pub fn delivered(&self) {
        let Ok(_pins) = pin_staging(&self.folder) else { return };
        let _ = reminder_stamp(&self.stamp);
    }
}

struct Scan<'a> {
    apply: bool,
    deadline: Option<Instant>,
    grace: bool,
    recent: HashMap<String, Option<HashSet<String>>>,
    warnings: &'a mut Vec<ExpiryWarning>,
}

// Missing history is normal for older Explorer sessions. A damaged or
// contradictory ledger might hide an unpublished edit, so fail closed.
fn visit_runs(
    series: &SeriesRef,
    deadline: Option<Instant>,
    mut visit: impl FnMut(Entry) -> io::Result<()>,
) -> io::Result<()> {
    let ledger = series.ledger_path();
    match regular(&ledger) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        other => {
            other?;
        }
    }
    let data = fs::read(ledger)?;
    for raw in data.split(|b| *b == b'\n').filter(|line| !line.is_empty()) {
        if expired(deadline) {
            return Err(io::Error::other("scan timeout"));
        }
        if let Line::Run(e) = serde_json::from_slice(raw)? {
            visit(e)?;
        }
    }
    Ok(())
}

fn recorded(series: &SeriesRef, id: &str, deadline: Option<Instant>) -> io::Result<(Option<Entry>, bool)> {
    let mut found = None;
    let mut resolved = false;
    visit_runs(series, deadline, |e| {
        if e.run_id == id {
            if found.replace(e).is_some() {
                return Err(io::Error::other("ambiguous run history"));
            }
        } else if matches!(e.outcome, Outcome::Published | Outcome::NoOutput) && e.resolves.iter().any(|r| r == id) {
            resolved = true;
        }
        Ok(())
    })?;
    Ok((found, resolved))
}

impl Scan<'_> {
    // A recent copy can only go if the ledger has a digest. Cache that
    // hint per family for one bounded pass. A positive hit still requires
    // fresh grouping, locks, history and file verification.
    fn recent_only(&mut self, path: &Path, id: &str, item: &mut Item) -> io::Result<bool> {
        let Ok(family) = SeriesRef::from_path(path) else { return Ok(false) };
        let entry = self.recent.entry(family.key());
        let candidates = match entry {
            std::collections::hash_map::Entry::Occupied(e) => e.into_mut(),
            std::collections::hash_map::Entry::Vacant(e) => {
                if crate::lock::SeriesLock::is_held(&family.ledger_path().with_extension("gate"))? || busy(&family)? {
                    e.insert(None)
                } else {
                    let mut ids = HashSet::new();
                    visit_runs(&family, self.deadline, |run| {
                        if run.output_sha256.is_some() && run.outcome != Outcome::Published {
                            ids.insert(run.run_id);
                        }
                        Ok(())
                    })?;
                    e.insert(Some(ids))
                }
            }
        };
        match candidates {
            Some(ids) if ids.contains(id) => return Ok(false),
            Some(_) => {
                item.state = "retained";
                item.reason = "recent";
            }
            None => item.reason = "busy",
        }
        Ok(true)
    }

    fn inspect_run(&mut self, folder: &Path, run: &Path, item: &mut Item) -> io::Result<()> {
        let apply = self.apply;
        let deadline = self.deadline;
        let guard = pin(run)?;
        let mut entries = fs::read_dir(run)?;
        let Some(entry) = entries.next().transpose()? else {
            item.state = "empty";
            item.reason = "ownership_unknown";
            return Ok(());
        };
        if entries.next().is_some() {
            item.reason = "unexpected_contents";
            return Ok(());
        }
        item.path = entry.path();
        let meta = entry.metadata()?;
        if !meta.is_file() || meta.file_attributes() & REPARSE_POINT != 0 {
            return Err(io::Error::other("not a regular file"));
        }
        let name = entry.file_name();
        let Some(name) = name.to_str().filter(|s| Version::parse(s).is_some()) else {
            item.reason = "unknown_name";
            return Ok(());
        };
        item.bytes = meta.len();
        let mut latest = meta.modified()?.max(meta.created()?);
        let Some(id) = run.file_name().and_then(|id| id.to_str()) else { return Ok(()) };
        item.reason = "unknown_history";
        let Some(pid) = run_pid(id) else { return Ok(()) };
        if item.bytes == 0 {
            return Ok(());
        }
        let path = folder.join(name);
        if deadline.is_some() && !old(latest) && self.recent_only(&path, id, item)? {
            return Ok(());
        }
        latest = latest.max(guard.metadata()?.created()?);
        let Ok(series) = SeriesRef::resolve(&path) else {
            item.reason = "unknown_group";
            return Ok(());
        };
        if busy(&series)? {
            item.reason = "busy";
            return Ok(());
        }
        if !single_copy(run, &item.path)? {
            item.reason = "unexpected_contents";
            return Ok(());
        }
        let (series, _writer) = if apply {
            let Ok(pinned) = SeriesRef::pinned(&path) else {
                item.reason = "unknown_group";
                return Ok(());
            };
            let writer = crate::lock::SeriesLock::acquire(&pinned.lock_path(), Duration::ZERO)?;
            if writer.is_none() || crate::lock::SeriesLock::is_held(&pinned.manual_path())? {
                item.reason = "busy";
                return Ok(());
            }
            (pinned, writer)
        } else {
            (series, None)
        };
        let Ok(members) = series.members() else {
            item.reason = "unknown_group";
            return Ok(());
        };
        if members.is_empty() {
            item.reason = "unknown_group";
            return Ok(());
        }
        item.reason = "invalid_history";
        let (entry, resolved) = recorded(&series, id, deadline)?;
        let mut expected = None;
        let mut recovery = false;
        let mut unresolved = false;
        if let Some(e) = &entry {
            item.outcome = Some(e.outcome);
            // F12 keeps the original staging name even after a previous
            // checkpoint moved the next publication target.
            let retargeted = e.holder.as_deref() == Some("Explorer")
                && e.unpublished_edit.is_none()
                && id.split('-').count() == 5
                && series.admits(&e.output);
            if e.pid != pid
                || (e.unpublished_edit.as_ref().unwrap_or(&e.output) != name && !retargeted)
                || e.outcome == Outcome::Published
                || !series.admits(&e.base)
            {
                return Ok(());
            }
            // Never expire a draft on file times alone if its recorded finish cannot be represented.
            latest = latest.max(SystemTime::try_from(e.finished_at).map_err(io::Error::other)?);
            unresolved = e.unpublished_edit.is_some() && !resolved;
            recovery = e.unpublished_edit.is_some()
                || e.outcome == Outcome::Abandoned
                || (e.holder.as_deref() == Some("Explorer") && e.outcome != Outcome::NoOutput);
            if !recovery && e.output == name {
                expected = e.output_sha256;
            }
        }
        item.review = old(latest);
        item.reason = "manual_recovery";
        if unresolved {
            if !item.review {
                return Ok(());
            }
            let stamp = folder.join(format!(".xllock/staging-warning-{id}"));
            match marker(&stamp, false)? {
                Some(t) if t >= latest => {
                    if !old(t) {
                        return Ok(());
                    }
                }
                _ => {
                    if apply {
                        self.warnings.push(ExpiryWarning { path: item.path.clone(), folder: folder.to_owned(), stamp });
                    }
                    return Ok(());
                }
            }
        }
        if self.grace && elapsed(latest, RETENTION) {
            item.reason = "unverified";
            if expired(deadline) {
                return Err(io::Error::other("maintenance budget exhausted"));
            }
            if single_copy(run, &item.path)? && discard::aged(&item.path, &meta, RETENTION, apply)? {
                item.state = if apply { "removed" } else { "eligible" };
                item.reason = "expired";
            }
            return Ok(());
        }
        if recovery {
            return Ok(());
        }
        item.state = "retained";
        let Some(expected) = expected else {
            item.reason = if entry.is_none() { "unknown_history" } else { "no_digest" };
            return Ok(());
        };
        item.reason = "comparison_incomplete";
        let mut incomplete = false;
        for member in members.iter().rev() {
            if expired(deadline) {
                return Err(io::Error::other("maintenance budget exhausted"));
            }
            let survivor = folder.join(&member.file);
            let Ok(m) = regular(&survivor) else {
                incomplete = true;
                continue;
            };
            if m.len() != item.bytes {
                continue;
            }
            match discard::verify(&item.path, &survivor, expected, apply, deadline) {
                Ok(true) => {
                    item.state = if apply { "removed" } else { "eligible" };
                    item.reason = "verified_duplicate";
                    item.survivor = Some(survivor);
                    return Ok(());
                }
                Err(_) => incomplete = true,
                Ok(false) => (),
            }
        }
        if incomplete {
            return Err(io::Error::other("incomplete comparison"));
        }
        item.state = "retained";
        item.reason = "no_verified_match";
        Ok(())
    }
}

// Only accept the local timestamp, PID and optional checkpoint suffix
// generated by run. An arbitrary directory under staging is not ours.
fn run_pid(id: &str) -> Option<u32> {
    let mut parts = id.split('-');
    let date = parts.next()?;
    let time = parts.next()?;
    let ms = parts.next()?;
    for (part, length) in [(date, 8), (time, 6), (ms, 3)] {
        if part.len() != length || !part.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
    }
    jiff::civil::DateTime::strptime("%Y%m%d-%H%M%S", format!("{date}-{time}")).ok()?;
    let number = |s: &str| s.parse::<u32>().ok().filter(|n| *n > 0 && n.to_string() == s);
    let pid = number(parts.next()?)?;
    if let Some(index) = parts.next() {
        number(index)?;
    }
    parts.next().is_none().then_some(pid)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_age_prompts_review() {
        let mut s = Summary { count: 11, bytes: 101 * 1024 * 1024, ..Summary::default() };
        assert!(s.notice(Path::new(".")).is_none());
        s.review = 1;
        assert!(s.notice(Path::new(".")).is_some());
    }

    #[test]
    fn review_names_the_workbook_folder() {
        let folder = Path::new(r"C:\Sample O'Brien\$Reports");
        let summary = Summary { review: 1, ..Summary::default() };
        let message = summary.notice(folder).unwrap().message;
        assert!(message.contains(r"cleanup --root 'C:\Sample O''Brien\$Reports'"), "{message}");
    }

    #[test]
    fn slow_listing_still_allows_inspection() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.tmp/slow-listing");
        let folder = std::path::absolute(root.join(jiff::Timestamp::now().as_nanosecond().to_string())).unwrap();
        let staging = folder.join(".xllock/staging");
        for name in ["one", "two", "three"] {
            fs::create_dir_all(staging.join(name)).unwrap();
        }
        let mut seen = HashSet::new();
        for start in 0..3 {
            let mut report = Report::default();
            report.scan(&folder, true, Some(Pass { deadline: Instant::now(), start }));
            assert_eq!(report.empty_directories, 1);
            assert!(report.incomplete);
            seen.insert(report.items[0].path.clone());
        }
        assert_eq!(seen.len(), 3);
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    #[ignore = "local timing probe, run with --release --ignored --nocapture"]
    fn maintenance_timing() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.tmp/cleanup-bench");
        fs::create_dir_all(&root).unwrap();
        let folder = std::path::absolute(root.join(format!(
            "{}-{}",
            std::process::id(),
            jiff::Timestamp::now().as_nanosecond()
        )))
        .unwrap();
        fs::create_dir(&folder).unwrap();
        let staging = folder.join(".xllock").join("staging");
        fs::create_dir_all(&staging).unwrap();
        fs::write(folder.join("Lead_260101_0900.xlsx"), "base").unwrap();
        let mut prior = 0;
        for count in [0, 10, 150] {
            for i in prior + 1..=count {
                let run = staging.join(format!("20260101-100000-000-{i}"));
                fs::create_dir(&run).unwrap();
                fs::write(run.join("Lead_260101_1000.xlsx"), "example").unwrap();
            }
            prior = count;
            let mut elapsed = Vec::new();
            let mut complete = 0;
            for _ in 0..21 {
                let start = Instant::now();
                let (s, _, _) = maintain(&folder);
                elapsed.push(start.elapsed());
                if !s.incomplete {
                    assert_eq!(s.count, count);
                    complete += 1;
                }
            }
            elapsed.sort_unstable();
            eprintln!("{count} staged, median {:?}, p95 {:?}, complete {complete}/21", elapsed[10], elapsed[19]);
        }
        fs::remove_dir_all(folder).unwrap();
    }
}
