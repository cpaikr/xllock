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
/// that does not parse (a newer xllock's, a torn write, or bytes that are
/// not UTF-8) is skipped.
pub fn read(path: &Path) -> std::io::Result<Vec<Entry>> {
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e),
    };
    Ok(bytes.split(|b| *b == b'\n').filter_map(|line| serde_json::from_slice(line).ok()).collect())
}

#[cfg(test)]
mod tests {
    #[test]
    fn lines_that_do_not_parse_are_skipped() {
        let dir = std::env::temp_dir().join(format!("xllock-ledger-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("Lead.xlsx.jsonl");
        let good = r#"{"finishedAt":"2026-12-10T12:00:00Z","runId":"r","holder":null,"pid":1,"base":"Lead_261210_1600.xlsx","baseSha256":"0000000000000000000000000000000000000000000000000000000000000000","output":"Lead_261210_1601.xlsx","outcome":"published","outputSha256":null,"childExitCode":0}"#;
        let mut bytes = b"{\"torn\": \xea\xb9".to_vec();
        bytes.extend_from_slice(b"\n");
        bytes.extend_from_slice(good.as_bytes());
        bytes.extend_from_slice(b"\n");
        std::fs::write(&path, bytes).unwrap();
        let entries = super::read(&path).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].output, "Lead_261210_1601.xlsx");
    }
}
