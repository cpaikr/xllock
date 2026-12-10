//! `.xllock/<series>.jsonl`: one line per run that started its child.

use std::io::Write as _;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::digest::Digest;

/// How a run that started its child ended.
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
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Entry {
    pub finished_at: jiff::Timestamp,
    pub run_id: String,
    pub holder: Option<String>,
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
}

impl Entry {
    /// Whether this run published `file` with these bytes.
    pub fn published(&self, file: &str, digest: Digest) -> bool {
        self.outcome == Outcome::Published
            && self.output.to_lowercase() == file.to_lowercase()
            && self.output_sha256 == Some(digest)
    }
}

pub fn append(path: &Path, entry: &Entry) -> std::io::Result<()> {
    let mut line = serde_json::to_vec(entry).map_err(std::io::Error::other)?;
    line.push(b'\n');
    // One write per line; appends are serialized by the series lock.
    std::fs::OpenOptions::new().create(true).append(true).open(path)?.write_all(&line)
}

/// Every entry that parses, oldest first. A missing ledger is empty; a line
/// that does not parse (a newer xllock's, or a torn write) is skipped.
pub fn read(path: &Path) -> std::io::Result<Vec<Entry>> {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e),
    };
    Ok(text.lines().filter_map(|line| serde_json::from_str(line).ok()).collect())
}
