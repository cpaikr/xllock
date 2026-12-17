//! A decision is local to one directory, prefix and extension. Keep the
//! original append-only history across split/join and filter by output.

use std::collections::BTreeSet;
use std::fs::{self, File};
use std::io::{self, Write as _};
use std::os::windows::fs::MetadataExt as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use super::{SeriesRef, Version};
use crate::Digest;
use crate::activity::plain_directory;
use crate::error::{Error, NoSeriesReason};
use crate::ledger::{self, Line, UnpublishedEdit};
use crate::lock::{SeriesLock, open_lock_file};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "lowercase", deny_unknown_fields)]
pub(crate) enum Rule {
    Auto,
    Split,
    Join { suffixes: BTreeSet<String> },
}

impl Rule {
    pub(crate) fn read(state: &Path, key: &str) -> io::Result<Self> {
        let path = state.join(format!("{key}.series.json"));
        // audit and hook must never follow a redirected decision ledger.
        let meta = match plain_directory(state).and_then(|()| fs::symlink_metadata(&path)) {
            Ok(meta) => meta,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Self::Auto),
            Err(e) => return Err(e),
        };
        if !meta.is_file() || meta.file_attributes() & crate::activity::REPARSE_POINT != 0 {
            return Err(io::Error::other("expected a regular local series rule"));
        }
        Ok(serde_json::from_slice(&fs::read(path)?)?)
    }

    fn save(&self, path: &Path) -> io::Result<()> {
        // A crash must leave either the previous decision or the new one.
        let tmp = path.with_extension(format!("{}-{}.tmp", std::process::id(), jiff::Timestamp::now().as_nanosecond()));
        let mut file = File::create_new(&tmp)?;
        file.write_all(&serde_json::to_vec(self)?)?;
        file.sync_all()?;
        drop(file);
        fs::rename(tmp, path)
    }

    pub(super) fn accepts(&self, selected: &str, other: &str) -> bool {
        match self {
            Self::Join { suffixes } => suffixes.contains(selected) && suffixes.contains(other),
            Self::Split | Self::Auto => selected == other,
        }
    }

    fn ambiguous(&self, selected: &str, versions: &[Version]) -> bool {
        *self != Self::Split && versions.iter().any(|v| !self.accepts(selected, &v.suffix()))
    }
}

#[derive(Debug)]
pub(super) struct Pin {
    _gate: File,
    _legacy: Option<File>,
}

fn busy() -> Error {
    Error::Locked { series: None, waited: Duration::ZERO, holder: None }
}

fn shared(path: &Path) -> Result<File, Error> {
    let file = open_lock_file(path).map_err(Error::io("open", path))?;
    match file.try_lock_shared() {
        Ok(()) => Ok(file),
        Err(fs::TryLockError::WouldBlock) => Err(busy()),
        Err(fs::TryLockError::Error(e)) => Err(Error::io("lock", path)(e)),
    }
}

impl SeriesRef {
    fn rule_path(&self) -> PathBuf {
        self.state_dir().join(format!("{}.series.json", self.family_key()))
    }

    fn read_rule(&self) -> Result<Rule, Error> {
        Rule::read(&self.state_dir(), &self.family_key()).map_err(Error::io("read", self.rule_path()))
    }

    pub(crate) fn resolve(path: &Path) -> Result<Self, Error> {
        let mut series = Self::from_path(path).map_err(|why| Error::not_a_series(path, why))?;
        series.rule = series.read_rule()?;
        Ok(series)
    }

    fn gate(&self) -> Result<PathBuf, Error> {
        let state = self.state_dir();
        fs::create_dir_all(&state).and_then(|()| plain_directory(&state)).map_err(Error::io("prepare", &state))?;
        Ok(state.join(format!("{}.gate", self.family_key())))
    }

    fn family_lock(&self) -> PathBuf {
        self.state_dir().join(format!("{}.lock", self.family_key()))
    }

    /// Pin before queuing. Recheck under the gate in case the decision
    /// changed after the read-only preflight. Split writers also share the
    /// original lock to exclude a concurrent pre-rules writer.
    pub(crate) fn pinned(path: &Path) -> Result<Self, Error> {
        let mut series = Self::resolve(path)?;
        if series.members()?.is_empty() {
            return Err(missing(path));
        }
        let gate = shared(&series.gate()?)?;
        series.check_rule()?;
        let legacy = if series.rule == Rule::Split { Some(shared(&series.family_lock())?) } else { None };
        series.pin = Some(Arc::new(Pin { _gate: gate, _legacy: legacy }));
        Ok(series)
    }

    fn check_rule(&self) -> Result<(), Error> {
        if self.read_rule()? != self.rule {
            return Err(Error::SeriesChanged);
        }
        Ok(())
    }

    /// Check on every use, including after a wait and before publication.
    pub(crate) fn members(&self) -> Result<Vec<Version>, Error> {
        let mut versions = self.candidates()?;
        self.check_rule()?;
        if self.rule.ambiguous(&self.suffix, &versions) {
            return Err(Error::SeriesAmbiguous { members: versions.into_iter().map(|v| v.file).collect() });
        }
        if self.rule == Rule::Split {
            versions.retain(|v| v.suffix() == self.suffix);
        }
        Ok(versions)
    }

    pub(crate) fn history(&self) -> io::Result<Vec<Line>> {
        let mut lines = ledger::read(&self.ledger_path())?;
        lines.retain(|line| line.run().is_some_and(|e| self.admits(&e.output)));
        Ok(lines)
    }

    /// Unresolved Explorer edits of this group. A run may resolve one under
    /// another grouping, so every line counts as a possible resolution.
    pub(crate) fn unpublished_edits(&self) -> io::Result<Vec<UnpublishedEdit>> {
        let mut edits = ledger::unpublished_edits(&ledger::read(&self.ledger_path())?, &self.staging_dir());
        edits.retain(|e| e.staged.file_name().and_then(|n| n.to_str()).is_some_and(|n| self.admits(n)));
        Ok(edits)
    }

    fn report(&self, versions: &[Version]) -> Result<Report, Error> {
        let members: Vec<_> = versions.iter().map(|v| v.file.clone()).collect();
        let identity =
            serde_json::to_vec(&(&self.rule, &members)).map_err(|e| Error::io("encode", self.rule_path())(e.into()))?;
        let revision = Digest::of_reader(identity.as_slice()).map_err(Error::io("digest", self.rule_path()))?;
        Ok(Report {
            mode: match self.rule {
                Rule::Auto => "auto",
                Rule::Split => "split",
                Rule::Join { .. } => "join",
            },
            members,
            ambiguous: self.rule.ambiguous(&self.suffix, versions),
            revision,
        })
    }
}

fn missing(path: &Path) -> Error {
    Error::NoSeries { path: path.into(), reason: NoSeriesReason::NoMembers }
}

#[derive(Debug, Serialize)]
pub struct Report {
    pub mode: &'static str,
    pub ambiguous: bool,
    pub members: Vec<String>,
    pub revision: Digest,
}

#[derive(Clone, Copy)]
pub enum Decision {
    Split,
    Join,
}

pub fn show(path: &Path) -> Result<Report, Error> {
    let series = SeriesRef::resolve(path)?;
    let versions = series.candidates()?;
    if versions.is_empty() {
        return Err(missing(path));
    }
    series.report(&versions)
}

fn exclusive(path: &Path) -> Result<SeriesLock, Error> {
    SeriesLock::acquire(path, Duration::ZERO).map_err(Error::io("lock", path))?.ok_or_else(busy)
}

pub fn decide(path: &Path, decision: Decision, expected: Option<Digest>) -> Result<Report, Error> {
    let mut series = SeriesRef::resolve(path)?;
    if !path.is_file() {
        return Err(missing(path));
    }
    let _gate = exclusive(&series.gate()?)?;
    let _manual = exclusive(&series.state_dir().join(format!("{}.manual", series.family_key())))?;
    let _writer = exclusive(&series.family_lock())?;
    series.check_rule()?;
    let versions = series.candidates()?;
    if let Some(expected) = expected
        && series.report(&versions)?.revision != expected
    {
        return Err(Error::SeriesChanged);
    }
    if !versions.iter().any(|v| v.suffix() == series.suffix) {
        return Err(missing(path));
    }
    series.rule = match decision {
        Decision::Split => Rule::Split,
        Decision::Join => Rule::Join { suffixes: versions.iter().map(Version::suffix).collect() },
    };
    let dest = series.rule_path();
    series.rule.save(&dest).map_err(Error::io("save", dest))?;
    series.report(&versions)
}
