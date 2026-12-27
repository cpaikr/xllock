//! `audit`: the managed series under a folder, and the members of each that
//! were saved outside xllock. Names only: no workbook is opened or hashed.
//!
//! A series is managed when its folder has a ledger,
//! `.xllock/<series>.jsonl`. A member is unrecorded when it sorts after the
//! ledger's last published output and the ledger did not publish it. A
//! series whose ledger has published nothing has no unrecorded members: its
//! versions so far were all made before xllock was used on it.

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::Instant;

use crate::error::Error;
use crate::ledger::{self, Line, Outcome};
use crate::series::rules::Rule;
use crate::series::{self, Version};

/// Folders the walk never enters, besides every dot-folder: build output
/// and dependency trees, and Windows' per-user application data, which hold
/// no managed series. From a user profile `AppData` holds most folders.
const SKIPPED: [&str; 3] = ["AppData", "node_modules", "target"];

/// How far the walk may go.
#[derive(Debug, Clone, Copy)]
pub struct Limits {
    /// Folders deeper than this below the root are not listed.
    pub max_depth: usize,
    /// No folder is listed after this instant.
    pub deadline: Option<Instant>,
}

impl Limits {
    pub const DEFAULT_DEPTH: usize = 12;
}

/// The folders under a root that have a `.xllock/` folder.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Walk {
    /// In the order found: breadth first, so shallow folders come first.
    pub folders: Vec<PathBuf>,
    /// The depth or time limit left folders unlisted.
    pub truncated: bool,
    /// Folders that could not be listed and were passed over.
    pub unreadable: usize,
}

impl Walk {
    /// Explicit scans have no deadline, so only depth can truncate them.
    pub fn scan_issues(&self, max_depth: usize) -> Vec<String> {
        let mut issues = Vec::new();
        if self.truncated {
            issues.push(format!(
                "Some folders exceed the maximum depth of {max_depth}. Use --max-depth unlimited to include them."
            ));
        }
        if self.unreadable > 0 {
            issues.push(format!("Folders that could not be read: {}.", self.unreadable));
        }
        issues
    }
}

fn skipped(name: &str) -> bool {
    name.starts_with('.') || SKIPPED.iter().any(|s| name.eq_ignore_ascii_case(s))
}

/// Walks `root` breadth first for folders holding a `.xllock/` folder,
/// without entering `.git`, `.tmp`, any other dot-folder, `node_modules`,
/// `target`, or `AppData`, and without following links or junctions. A folder that cannot
/// be listed is counted and passed over; the root is listed like any other.
pub fn walk(root: &Path, limits: Limits) -> Walk {
    let mut out = Walk::default();
    let mut queue = std::collections::VecDeque::from([(root.to_path_buf(), 0)]);
    while let Some((dir, depth)) = queue.pop_front() {
        if limits.deadline.is_some_and(|d| Instant::now() >= d) {
            out.truncated = true;
            break;
        }
        let Ok(entries) = std::fs::read_dir(&dir) else {
            out.unreadable += 1;
            continue;
        };
        let mut managed = false;
        for entry in entries {
            let Ok(entry) = entry else {
                out.unreadable += 1;
                break;
            };
            // From the listing itself on Windows; a link or junction is not
            // a directory here, so it is never followed.
            if !entry.file_type().is_ok_and(|t| t.is_dir()) {
                continue;
            }
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if name == ".xllock" {
                managed = true;
            } else if !skipped(&name) {
                if depth < limits.max_depth {
                    queue.push_back((entry.path(), depth + 1));
                } else {
                    out.truncated = true;
                }
            }
        }
        if managed {
            out.folders.push(dir);
        }
    }
    out
}

/// How much of each ledger is read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reading {
    /// The whole ledger.
    Whole,
    /// Only its lines from the last published output on, read backwards
    /// from the end. Each published output is later than every member
    /// before it, so earlier ones cannot sort after the last one.
    Tail,
}

fn read_ledger(path: &Path, reading: Reading) -> std::io::Result<Vec<Line>> {
    match reading {
        Reading::Whole => ledger::read(path),
        Reading::Tail => ledger::since_last_published(path),
    }
}

/// One managed series and what was saved outside xllock.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Managed {
    pub folder: PathBuf,
    /// As the members spell it, or from the ledger's name when the folder
    /// holds no member.
    pub name: String,
    pub extension: String,
    pub suffix: Option<String>,
    /// The highest published output in this group, if any.
    pub last_published: Option<String>,
    /// Members after it that the ledger did not publish, oldest first.
    pub unrecorded: Vec<String>,
}

/// The members of `versions` (oldest first) saved outside xllock, and the
/// highest output the ledger published.
pub fn unrecorded(versions: &[Version], lines: &[Line]) -> (Option<String>, Vec<String>) {
    let published: Vec<&str> = lines
        .iter()
        .filter_map(Line::run)
        .filter(|e| e.outcome == Outcome::Published)
        .map(|e| e.output.as_str())
        .collect();
    let Some(last) = published.last() else { return (None, Vec::new()) };
    // After a join, independent writers may have published out of stamp
    // order. Compare against the highest publication across both histories.
    let Some(last_version) = published
        .iter()
        .filter_map(|p| Version::parse(p))
        .max_by(|a, b| a.stamp.cmp(&b.stamp).then_with(|| a.file.cmp(&b.file)))
    else {
        return (Some((*last).to_owned()), Vec::new());
    };
    let published: HashSet<String> = published.iter().map(|p| p.to_lowercase()).collect();
    let after = versions
        .iter()
        .filter(|v| v.is_after(&last_version) && !published.contains(&v.file.to_lowercase()))
        .map(|v| v.file.clone())
        .collect();
    (Some(last_version.file), after)
}

/// The managed series in `folder`, by name. A folder whose `.xllock/` holds
/// no ledger has none.
pub fn managed_in(folder: &Path, reading: Reading) -> std::io::Result<Vec<Managed>> {
    let state = folder.join(".xllock");
    let mut keys = Vec::new();
    let entries = match std::fs::read_dir(&state) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e),
    };
    for entry in entries {
        let entry = entry?;
        if let Some(key) = entry.file_name().to_str().and_then(|n| n.strip_suffix(".jsonl"))
            && entry.file_type()?.is_file()
        {
            keys.push(key.to_owned());
        }
    }
    if keys.is_empty() {
        return Ok(Vec::new());
    }
    keys.sort();
    let grouping = series::list(folder)?;
    let mut out = Vec::new();
    for key in keys {
        let rule = Rule::read(&state, &key)?;
        let path = state.join(format!("{key}.jsonl"));
        let found = grouping.series.iter().find(|s| s.key() == key);
        let (name, extension) = match found {
            Some(s) => (s.name.clone(), s.extension.clone()),
            None => key.rsplit_once('.').map_or_else(
                || (key.clone(), String::new()),
                |(name, extension)| (name.to_owned(), extension.to_owned()),
            ),
        };
        let versions = found.map_or(&[][..], |s| s.versions.as_slice());
        let record = |suffix, versions: &[Version], lines: &[Line]| {
            let (last_published, unrecorded) = unrecorded(versions, lines);
            Managed {
                folder: folder.to_owned(),
                name: name.clone(),
                extension: extension.clone(),
                suffix,
                last_published,
                unrecorded,
            }
        };
        // A single tail is sufficient only if every member shares one
        // publication history. Never attribute an unconfirmed suffix to it.
        let reading = if rule == Rule::Auto { reading } else { Reading::Whole };
        let mut lines = read_ledger(&path, reading)?;
        let last = lines
            .iter()
            .rev()
            .filter_map(Line::run)
            .find(|e| e.outcome == Outcome::Published)
            .and_then(|e| Version::parse(&e.output));
        let selected = last.as_ref().or(versions.first()).map(Version::suffix).unwrap_or_default();
        if rule == Rule::Auto && versions.iter().all(|v| v.suffix() == selected) {
            out.push(record(None, versions, &lines));
            continue;
        }
        if reading == Reading::Tail {
            lines = ledger::read(&path)?;
        }
        let partition = |suffix: String| match &rule {
            Rule::Join { suffixes } if suffixes.contains(&suffix) => None,
            _ => Some(suffix),
        };
        let mut groups = BTreeMap::<_, (Vec<Version>, Vec<Line>)>::new();
        for version in versions {
            groups.entry(partition(version.suffix())).or_default().0.push(version.clone());
        }
        for line in lines {
            if let Some(output) = line.run().and_then(|e| Version::parse(&e.output)) {
                groups.entry(partition(output.suffix())).or_default().1.push(line);
            }
        }
        for (suffix, (members, history)) in groups {
            out.push(record(suffix, &members, &history));
        }
    }
    Ok(out)
}

/// What `audit` found under a root.
#[derive(Debug, Clone)]
pub struct Audit {
    pub root: PathBuf,
    /// By folder in the order walked, then by name.
    pub series: Vec<Managed>,
    pub walk: Walk,
}

/// Every managed series under `root` with its unrecorded members, reading
/// whole ledgers. A managed folder whose ledgers or members cannot be read
/// counts as unreadable.
pub fn audit(root: &Path, limits: Limits) -> Result<Audit, Error> {
    let root = std::path::absolute(root).map_err(Error::io("read", root))?;
    match std::fs::metadata(&root) {
        Ok(meta) if meta.is_dir() => {}
        Ok(_) => return Err(Error::InvalidRoot { root }),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Err(Error::InvalidRoot { root }),
        Err(e) => return Err(Error::io("read", root)(e)),
    }
    let mut walk = walk(&root, limits);
    let mut series = Vec::new();
    for folder in &walk.folders {
        match managed_in(folder, Reading::Whole) {
            Ok(found) => series.extend(found),
            Err(_) => walk.unreadable += 1,
        }
    }
    Ok(Audit { root, series, walk })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn versions(names: &[&str]) -> Vec<Version> {
        let g = series::group(names.iter().copied());
        g.series.into_iter().next().map(|s| s.versions).unwrap_or_default()
    }

    fn published(output: &str) -> Line {
        serde_json::from_value(serde_json::json!({
            "finishedAt": "2026-12-10T12:00:00Z", "runId": "r", "holder": null, "pid": 1,
            "base": "Lead_261210_1600.xlsx", "baseSha256": "00".repeat(32), "output": output,
            "outcome": "published", "outputSha256": null, "childExitCode": 0
        }))
        .unwrap()
    }

    fn failed(output: &str) -> Line {
        let mut line = serde_json::to_value(published(output)).unwrap();
        line["outcome"] = "child_failed".into();
        serde_json::from_value(line).unwrap()
    }

    #[test]
    fn members_after_the_last_published_output_are_unrecorded() {
        let members = versions(&[
            "Lead_261210_1600.xlsx",
            "Lead_261210_1700.xlsx",
            "Lead_261210_1700_review.xlsx",
            "Lead_261210_1800.xlsx",
        ]);
        let lines = [published("Lead_261210_1700.xlsx"), failed("Lead_261210_1900.xlsx")];
        let (last, after) = unrecorded(&members, &lines);
        assert_eq!(last.as_deref(), Some("Lead_261210_1700.xlsx"));
        // Same minute, later name: after it in series order.
        assert_eq!(after, ["Lead_261210_1700_review.xlsx", "Lead_261210_1800.xlsx"]);
    }

    #[test]
    fn a_ledger_that_published_nothing_has_nothing_unrecorded() {
        let members = versions(&["Lead_261210_1600.xlsx", "Lead_261210_1800.xlsx"]);
        assert_eq!(unrecorded(&members, &[failed("Lead_261210_1700.xlsx")]), (None, Vec::new()));
        assert_eq!(unrecorded(&members, &[]), (None, Vec::new()));
    }

    #[test]
    fn a_published_output_is_never_unrecorded() {
        // Published twice in a row, case differing on disk.
        let members = versions(&["Lead_261210_1600.xlsx", "LEAD_261210_1700.xlsx", "Lead_261210_1800.xlsx"]);
        let lines = [published("Lead_261210_1800.xlsx"), published("Lead_261210_1700.xlsx")];
        let (_, after) = unrecorded(&members, &lines);
        assert!(after.is_empty(), "{after:?}");
    }
}
