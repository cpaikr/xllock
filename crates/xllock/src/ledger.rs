//! `.xllock/<series>.jsonl`: one line per run that got past the checks
//! before its child, and one per run those checks refused.

use std::collections::HashSet;
use std::io::{Read as _, Seek as _, SeekFrom, Write as _};
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::digest::Digest;
use crate::lock::HolderRecord;

/// How a run that got past the checks ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    /// The output was moved into the series.
    Published,
    /// The child exited zero without saving.
    NoOutput,
    ChildFailed,
    BaseModified,
    PublishFailed,
    /// An Explorer edit ended without its close being confirmed, leaving a
    /// changed working copy. xllock before 0.3.3 skips these lines.
    Abandoned,
}

/// One ledger line. A line is told apart by its `outcome`: `refused` is a
/// [`Refusal`], any other is an [`Entry`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Line {
    Run(Entry),
    Refused(Refusal),
}

impl Line {
    /// The run this line records, unless it records a refusal.
    pub const fn run(&self) -> Option<&Entry> {
        match self {
            Self::Run(entry) => Some(entry),
            Self::Refused(_) => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Entry {
    pub finished_at: jiff::Timestamp,
    pub run_id: String,
    pub holder: Option<String>,
    /// The intended edit, absent before 0.2.0.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    pub pid: u32,
    pub base: String,
    pub base_sha256: Digest,
    /// The output's file name, whether or not it was published.
    pub output: String,
    pub outcome: Outcome,
    /// Of the staged output, when the child saved one.
    pub output_sha256: Option<Digest>,
    /// `None` when the child could not be started.
    pub child_exit_code: Option<i32>,
    /// The three timings are absent from lines written before 0.1.2.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub waited_ms: Option<u64>,
    /// From starting the child to its exit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub child_ms: Option<u64>,
    /// xllock's own time, from its start to this entry, less the wait and
    /// the child.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub overhead_ms: Option<u64>,
    /// The working copy's file name in this run's staging folder, when an
    /// Explorer edit ended with changes that were not published.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unpublished_edit: Option<String>,
    /// The run ids of unpublished edits this run accounted for. They count
    /// only when the run succeeded.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub resolves: Vec<String>,
}

/// An Explorer edit that ended without becoming a version.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UnpublishedEdit {
    pub run_id: String,
    pub finished_at: jiff::Timestamp,
    /// The version the person was editing.
    pub base: String,
    pub staged: PathBuf,
}

/// Unpublished edits nobody has accounted for, oldest first. Deleting the
/// working copy settles one too. Never opens a workbook.
pub(crate) fn unpublished_edits(lines: &[Line], staging: &Path) -> Vec<UnpublishedEdit> {
    let runs = || lines.iter().filter_map(Line::run);
    let resolved: HashSet<&str> = runs()
        .filter(|e| matches!(e.outcome, Outcome::Published | Outcome::NoOutput))
        .flat_map(|e| e.resolves.iter().map(String::as_str))
        .collect();
    runs()
        .filter(|e| !resolved.contains(e.run_id.as_str()))
        .filter_map(|e| {
            let staged = staging.join(&e.run_id).join(e.unpublished_edit.as_ref()?);
            staged.is_file().then(|| UnpublishedEdit {
                run_id: e.run_id.clone(),
                finished_at: e.finished_at,
                base: e.base.clone(),
                staged,
            })
        })
        .collect()
}

impl Entry {
    /// Whether this run published `file` with these bytes.
    pub fn published(&self, file: &str, digest: Digest) -> bool {
        self.outcome == Outcome::Published
            && self.output.to_lowercase() == file.to_lowercase()
            && self.output_sha256 == Some(digest)
    }
}

/// A run that one of the checks before the child refused. It started no
/// child and published nothing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Refusal {
    pub finished_at: jiff::Timestamp,
    /// The refused caller's `--holder` label.
    pub holder: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    pub pid: u32,
    pub outcome: RefusedOutcome,
    #[serde(flatten)]
    pub refused: Refused,
    pub waited_ms: u64,
    /// xllock's own time, from its start to this line, less the wait.
    pub overhead_ms: u64,
}

/// The `outcome` of every [`Refusal`]: `"refused"`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RefusedOutcome {
    Refused,
}

/// Which check refused, as its `error.code`, and what it found.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "code", rename_all = "snake_case", rename_all_fields = "camelCase")]
pub enum Refused {
    /// `heldBy` is null when the holder record could not be read.
    Locked {
        held_by: Option<HeldBy>,
    },
    BaseMoved,
    /// How many members were open elsewhere.
    OpenElsewhere {
        open: usize,
    },
    AmbiguousLatest,
}

/// Who held the lock when a run was refused with `locked`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HeldBy {
    pub label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    pub pid: u32,
    pub run_id: String,
}

impl From<&HolderRecord> for HeldBy {
    fn from(h: &HolderRecord) -> Self {
        Self { label: h.label.clone(), message: h.message.clone(), pid: h.pid, run_id: h.run_id.clone() }
    }
}

/// Whole milliseconds, saturating.
pub fn millis(d: Duration) -> u64 {
    u64::try_from(d.as_millis()).unwrap_or(u64::MAX)
}

/// Appends one line with a single write at the end of the file, so lines
/// appended at once by several processes never interleave: a `locked`
/// refusal is appended without holding the lock.
pub fn append(path: &Path, line: &Line) -> std::io::Result<()> {
    // `append` opens for appending only, so each write lands at the end of
    // the file as one unit.
    let mut file = std::fs::OpenOptions::new().read(true).create(true).append(true).open(path)?;
    // An earlier append that was cut short left no newline; start a new
    // line so this one is not joined to the fragment and lost with it. Two
    // appends racing past a fragment leave an empty line, which is skipped.
    let mut bytes = Vec::new();
    if file.metadata()?.len() > 0 {
        let mut last = [0];
        file.seek(SeekFrom::End(-1))?;
        file.read_exact(&mut last)?;
        if last[0] != b'\n' {
            bytes.push(b'\n');
        }
    }
    bytes.extend(serde_json::to_vec(line).map_err(std::io::Error::other)?);
    bytes.push(b'\n');
    file.write_all(&bytes)
}

fn parse(bytes: &[u8]) -> Vec<Line> {
    bytes.split(|b| *b == b'\n').filter_map(|line| serde_json::from_slice(line).ok()).collect()
}

/// Every line that parses, oldest first. A missing ledger is empty; a line
/// that does not parse (a newer xllock's, a torn write, or bytes that are
/// not UTF-8) is skipped.
pub fn read(path: &Path) -> std::io::Result<Vec<Line>> {
    match std::fs::read(path) {
        Ok(bytes) => Ok(parse(&bytes)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(e),
    }
}

/// How many bytes from the end [`since_last_published`] reads first; each
/// further try reads eight times as many.
const FIRST_TAIL: u64 = 8 << 10;

/// The lines from the last published run entry to the end, oldest first, or
/// none when the ledger published nothing. Lines are parsed backwards from
/// the end of a tail that grows until it holds a published entry, so a long
/// ledger is not read or parsed whole. A line cut by the start of a tail is
/// not parsed.
pub fn since_last_published(path: &Path) -> std::io::Result<Vec<Line>> {
    let mut file = match std::fs::File::open(path) {
        Ok(file) => file,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e),
    };
    let len = file.metadata()?.len();
    let mut want = FIRST_TAIL;
    loop {
        let start = len.saturating_sub(want);
        file.seek(SeekFrom::Start(start))?;
        let mut tail = Vec::new();
        (&mut file).take(len - start).read_to_end(&mut tail)?;
        let whole = start == 0;
        let body =
            if whole { &tail[..] } else { tail.iter().position(|b| *b == b'\n').map_or(&[][..], |i| &tail[i + 1..]) };
        let mut lines = Vec::new();
        for raw in body.rsplit(|b| *b == b'\n') {
            let Ok(line) = serde_json::from_slice::<Line>(raw) else { continue };
            let published = line.run().is_some_and(|e| e.outcome == Outcome::Published);
            lines.push(line);
            if published {
                lines.reverse();
                return Ok(lines);
            }
        }
        if whole {
            return Ok(Vec::new());
        }
        want = want.saturating_mul(8);
    }
}

#[cfg(test)]
mod tests {
    use super::{Entry, HeldBy, Line, Outcome, Refusal, Refused, RefusedOutcome};

    fn dir(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("xllock-ledger-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn entry() -> Entry {
        Entry {
            finished_at: "2026-12-10T12:01:00Z".parse().unwrap(),
            run_id: "r".to_owned(),
            holder: None,
            message: None,
            pid: 1,
            base: "Lead_261210_1600.xlsx".to_owned(),
            base_sha256: serde_json::from_str(&format!("\"{}\"", "00".repeat(32))).unwrap(),
            output: "Lead_261210_1601.xlsx".to_owned(),
            outcome: Outcome::Published,
            output_sha256: None,
            child_exit_code: Some(0),
            waited_ms: Some(1),
            child_ms: Some(2),
            overhead_ms: Some(3),
            unpublished_edit: None,
            resolves: Vec::new(),
        }
    }

    fn refusal(refused: Refused) -> Refusal {
        Refusal {
            finished_at: "2026-12-10T12:02:00Z".parse().unwrap(),
            holder: Some("session B".to_owned()),
            message: None,
            pid: 2,
            outcome: RefusedOutcome::Refused,
            refused,
            waited_ms: 10_000,
            overhead_ms: 4,
        }
    }

    const OLD: &str = r#"{"finishedAt":"2026-12-10T12:00:00Z","runId":"r","holder":null,"pid":1,"base":"Lead_261210_1600.xlsx","baseSha256":"0000000000000000000000000000000000000000000000000000000000000000","output":"Lead_261210_1601.xlsx","outcome":"published","outputSha256":null,"childExitCode":0}"#;

    #[test]
    fn lines_that_do_not_parse_are_skipped() {
        let dir = dir("skip");
        let path = dir.join("Lead.xlsx.jsonl");
        let mut bytes = b"{\"torn\": \xea\xb9".to_vec();
        bytes.extend_from_slice(b"\n");
        bytes.extend_from_slice(OLD.as_bytes());
        bytes.extend_from_slice(b"\n");
        std::fs::write(&path, bytes).unwrap();
        let lines = super::read(&path).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0].run().unwrap().output, "Lead_261210_1601.xlsx");
    }

    #[test]
    fn a_line_written_before_timings_were_recorded_still_parses() {
        let line: Line = serde_json::from_str(OLD).unwrap();
        let entry = line.run().expect("a run entry");
        assert_eq!((entry.waited_ms, entry.child_ms, entry.overhead_ms), (None, None, None));
        // Written back, it has no timing fields rather than nulls.
        assert_eq!(serde_json::to_string(&line).unwrap(), OLD);
    }

    #[test]
    fn refusals_round_trip_with_their_code_and_are_not_runs() {
        let held_by = HeldBy { label: Some("session A".to_owned()), message: None, pid: 7, run_id: "r7".to_owned() };
        let cases = [
            (
                Refused::Locked { held_by: Some(held_by) },
                r#""code":"locked","heldBy":{"label":"session A","pid":7,"runId":"r7"}"#,
            ),
            (Refused::Locked { held_by: None }, r#""code":"locked","heldBy":null"#),
            (Refused::BaseMoved, r#""code":"base_moved""#),
            (Refused::OpenElsewhere { open: 2 }, r#""code":"open_elsewhere","open":2"#),
            (Refused::AmbiguousLatest, r#""code":"ambiguous_latest""#),
        ];
        for (refused, fields) in cases {
            let line = Line::Refused(refusal(refused));
            let text = serde_json::to_string(&line).unwrap();
            assert!(text.contains(r#""outcome":"refused""#) && text.contains(fields), "{text}");
            assert!(text.contains(r#""waitedMs":10000,"overheadMs":4"#), "{text}");
            let back: Line = serde_json::from_str(&text).unwrap();
            assert_eq!(back, line);
            assert!(back.run().is_none());
        }
        // An outcome this version does not know is not a refusal.
        assert!(serde_json::from_str::<Line>(&OLD.replace("published", "someday")).is_err());
    }

    #[test]
    fn an_append_after_a_cut_short_line_starts_its_own_line() {
        let dir = dir("tail");
        let path = dir.join("lead.xlsx.jsonl");
        std::fs::write(&path, r#"{"finishedAt":"2026-12-10T12:00:00Z","runId":"#).unwrap();
        let line = Line::Run(entry());
        super::append(&path, &line).unwrap();
        super::append(&path, &line).unwrap();
        let lines = super::read(&path).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(lines, [line.clone(), line]);
        assert_eq!(text.lines().count(), 3, "{text}");
    }

    #[test]
    fn concurrent_appends_never_interleave() {
        let dir = dir("concurrent");
        let path = dir.join("lead.xlsx.jsonl");
        let threads = 8;
        let each = 50;
        std::thread::scope(|s| {
            for t in 0..threads {
                let path = &path;
                s.spawn(move || {
                    for i in 0..each {
                        // Long labels make a torn or interleaved write likely
                        // to show if appends were not single writes.
                        let mut r = refusal(Refused::OpenElsewhere { open: i });
                        r.holder = Some(format!("{t}-{i}-{}", "x".repeat(2000)));
                        super::append(path, &Line::Refused(r)).unwrap();
                    }
                });
            }
        });
        let text = std::fs::read_to_string(&path).unwrap();
        let lines = super::read(&path).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(text.lines().count(), threads * each);
        assert_eq!(lines.len(), threads * each, "every line parses");
    }

    #[test]
    fn since_last_published_reads_back_to_the_last_published_entry() {
        let dir = dir("since");
        let path = dir.join("lead.xlsx.jsonl");
        let mut failed = entry();
        failed.outcome = Outcome::ChildFailed;
        let mut first = entry();
        first.output = "Lead_261210_1500.xlsx".to_owned();
        super::append(&path, &Line::Run(first)).unwrap();
        // More than the first tail of refusals after the last published
        // entry, so the tail has to grow.
        super::append(&path, &Line::Run(entry())).unwrap();
        for _ in 0..100 {
            super::append(&path, &Line::Refused(refusal(Refused::AmbiguousLatest))).unwrap();
        }
        super::append(&path, &Line::Run(failed.clone())).unwrap();
        let lines = super::since_last_published(&path).unwrap();
        assert_eq!(lines.len(), 102);
        assert_eq!(lines[0], Line::Run(entry()));
        assert_eq!(lines[101], Line::Run(failed.clone()));

        let none = dir.join("none.jsonl");
        super::append(&none, &Line::Run(failed)).unwrap();
        assert!(super::since_last_published(&none).unwrap().is_empty());
        assert!(super::since_last_published(&dir.join("missing.jsonl")).unwrap().is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
