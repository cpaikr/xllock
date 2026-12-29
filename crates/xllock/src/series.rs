//! Which files form a version series, which is newest, and the next name.
//!
//! Family discovery restates `xldif`'s stamp parser and also accepts
//! `.xlsb`. The rules module resolves suffixes before selecting a base.

use std::path::{Path, PathBuf};

use crate::Error;
use crate::stamp::Stamp;

pub mod rules;
use rules::Rule;

/// One folder's workbook file names sorted into series.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Grouping {
    /// By name, then extension.
    pub series: Vec<Series>,
    /// Workbooks that belong to no series, by file name.
    pub skipped: Vec<Skipped>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Series {
    /// The file name before the stamp: `Lead` for `Lead_261210_1600.xlsx`.
    pub name: String,
    /// Lowercase, without the dot: `xlsx`, `xlsm`, or `xlsb`.
    pub extension: String,
    /// Oldest first.
    pub versions: Vec<Version>,
}

/// `lead.xlsx`: the series' name for its files under `.xllock/`.
fn key(name: &str, extension: &str) -> String {
    format!("{}.{extension}", name.to_lowercase())
}

impl Series {
    /// The series' name for its files under `.xllock/`, as
    /// [`SeriesRef::key`].
    pub fn key(&self) -> String {
        key(&self.name, &self.extension)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Version {
    pub file: String,
    pub stamp: Stamp,
    /// Byte offset of the stamp in `file`.
    stamp_at: usize,
}

impl Version {
    /// The version a member file name stands for, or `None` for a name
    /// that is not a stamped workbook.
    pub fn parse(file: &str) -> Option<Self> {
        parse(file).ok().flatten().map(|p| p.version)
    }

    /// Keep the separator so an empty trailing "_" is distinct from no suffix.
    pub(crate) fn suffix(&self) -> String {
        let stem = self.file.rsplit_once('.').expect("a workbook extension").0;
        stem[self.stamp_at + STAMP_LEN..].to_lowercase()
    }

    /// Whether this version sorts after `other` in its series: a later
    /// stamp, or the same stamp and a later file name.
    pub fn is_after(&self, other: &Self) -> bool {
        (self.stamp, &self.file) > (other.stamp, &other.file)
    }

    /// This version's file name with another stamp, everything else kept as
    /// it is spelled: `Lead_261210_1600_review.xlsx` becomes
    /// `Lead_261210_1642_review.xlsx`.
    pub fn with_stamp(&self, stamp: Stamp) -> String {
        let end = self.stamp_at + STAMP_LEN;
        format!("{}{stamp}{}", &self.file[..self.stamp_at], &self.file[end..])
    }
}

const STAMP_LEN: usize = "YYMMDD_HHMM".len();

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Skipped {
    pub file: String,
    pub reason: SkipReason,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SkipReason {
    /// `~$name.xlsx`: the owner file Excel writes while a workbook is open.
    LockFile,
    /// No `_YYMMDD_HHMM` stamp in the name.
    NoStamp,
}

/// A workbook name split by the stamp rule.
struct Parsed {
    name: String,
    extension: String,
    version: Version,
}

/// Splits a file name by the stamp rule, or says why it is not a member.
/// `Ok(None)` is a name that is not a workbook at all.
fn parse(file: &str) -> Result<Option<Parsed>, SkipReason> {
    let Some((stem, extension)) = workbook_stem(file) else { return Ok(None) };
    if file.starts_with("~$") {
        return Err(SkipReason::LockFile);
    }
    let (name, stamp, stamp_at) = split_stamp(stem).ok_or(SkipReason::NoStamp)?;
    Ok(Some(Parsed { name, extension, version: Version { file: file.to_owned(), stamp, stamp_at } }))
}

/// Sorts file names into series: names alike, ignoring case, before their
/// last `_YYMMDD_HHMM` stamp. Names that are not `.xlsx`, `.xlsm`, or
/// `.xlsb` are ignored; workbooks without a stamp and Excel's owner files are
/// listed as skipped.
pub fn group<'a>(files: impl IntoIterator<Item = &'a str>) -> Grouping {
    let mut out = Grouping::default();
    for file in files {
        let Parsed { name, extension, version } = match parse(file) {
            Ok(Some(parsed)) => parsed,
            Ok(None) => continue,
            Err(reason) => {
                out.skipped.push(Skipped { file: file.to_owned(), reason });
                continue;
            }
        };
        // Windows names are case-insensitive, so `lead_…` and `Lead_…` are
        // one series, named as its first file found spells it.
        let key = name.to_lowercase();
        match out.series.iter_mut().find(|s| s.name.to_lowercase() == key && s.extension == extension) {
            Some(series) => series.versions.push(version),
            None => out.series.push(Series { name, extension, versions: vec![version] }),
        }
    }
    for series in &mut out.series {
        // The stamp orders versions; the full name breaks a tie between
        // two saved in the same minute.
        series.versions.sort_by(|a, b| a.stamp.cmp(&b.stamp).then_with(|| a.file.cmp(&b.file)));
    }
    out.series.sort_by(|a, b| a.name.cmp(&b.name).then_with(|| a.extension.cmp(&b.extension)));
    out.skipped.sort_by(|a, b| a.file.cmp(&b.file));
    out
}

/// `(stem, lowercase extension)` for a member extension.
fn workbook_stem(file: &str) -> Option<(&str, String)> {
    let (stem, extension) = file.rsplit_once('.')?;
    let extension = extension.to_ascii_lowercase();
    (matches!(extension.as_str(), "xlsx" | "xlsm" | "xlsb") && !stem.is_empty()).then_some((stem, extension))
}

/// `(name, stamp, stamp offset)` from a stem whose last stamp is
/// `_YYMMDD_HHMM`, followed by the stem's end or by `_` and any suffix.
fn split_stamp(stem: &str) -> Option<(String, Stamp, usize)> {
    let parts: Vec<&str> = stem.split('_').collect();
    (1..parts.len().saturating_sub(1)).rev().find_map(|i| {
        let name = parts[..i].join("_");
        let stamp = Stamp::parse(parts[i], parts[i + 1])?;
        // The stamp starts after the name and its `_`.
        (!name.is_empty()).then(|| (name.clone(), stamp, name.len() + 1))
    })
}

/// The series a path names: the folder, and the name and extension that
/// the path's file name has under the stamp rule.
#[derive(Debug, Clone)]
pub struct SeriesRef {
    dir: PathBuf,
    name: String,
    extension: String,
    suffix: String,
    rule: Rule,
    // Clones of a manual reservation retain the same admission guard.
    pin: Option<std::sync::Arc<rules::Pin>>,
}

/// Why a path names no series.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotASeries {
    /// The file name is not a stamped `.xlsx`, `.xlsm`, or `.xlsb` workbook.
    NotStamped,
    /// The folder holds no member of the series.
    NoMembers,
    /// The series name is a Windows reserved device name (`NUL`, `COM1`…).
    ReservedName,
}

/// Windows reserved device names, which xllock refuses as series names.
/// The port number may also be a superscript one, two, or three.
fn reserved_device_name(name: &str) -> bool {
    let upper = name.to_ascii_uppercase();
    let port_digit = |n: &str| {
        let mut chars = n.chars();
        matches!((chars.next(), chars.next()), (Some('0'..='9' | '\u{b9}' | '\u{b2}' | '\u{b3}'), None))
    };
    matches!(upper.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || ["COM", "LPT"].iter().any(|prefix| upper.strip_prefix(prefix).is_some_and(port_digit))
}

impl SeriesRef {
    /// The series `path` (any version, existing or not) belongs to. The
    /// path is made absolute against the current directory.
    pub(crate) fn from_path(path: &Path) -> Result<Self, NotASeries> {
        let path = std::path::absolute(path).map_err(|_| NotASeries::NotStamped)?;
        let file = path.file_name().and_then(|f| f.to_str()).ok_or(NotASeries::NotStamped)?;
        let parsed = parse(file).ok().flatten().ok_or(NotASeries::NotStamped)?;
        let dir = path.parent().ok_or(NotASeries::NotStamped)?.to_path_buf();
        if reserved_device_name(&parsed.name) {
            return Err(NotASeries::ReservedName);
        }
        Ok(Self {
            dir,
            name: parsed.name,
            extension: parsed.extension,
            suffix: parsed.version.suffix(),
            rule: Rule::Auto,
            pin: None,
        })
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn extension(&self) -> &str {
        &self.extension
    }

    fn family_key(&self) -> String {
        key(&self.name, &self.extension)
    }

    pub fn split_suffix(&self) -> Option<&str> {
        (self.rule == Rule::Split).then_some(&self.suffix)
    }

    /// A split key contains no dot, so it cannot alias a prefix.extension key.
    pub fn key(&self) -> String {
        if let Some(suffix) = self.split_suffix() {
            let identity = format!("{}\0{suffix}", self.family_key());
            format!("split-{}", crate::Digest::of_bytes(identity.as_bytes()))
        } else {
            self.family_key()
        }
    }

    /// The `.xllock/` folder beside the members.
    pub fn state_dir(&self) -> PathBuf {
        self.dir.join(".xllock")
    }

    pub fn lock_path(&self) -> PathBuf {
        self.state_dir().join(format!("{}.lock", self.key()))
    }

    pub fn manual_path(&self) -> PathBuf {
        self.state_dir().join(format!("{}.manual", self.key()))
    }

    pub fn holder_path(&self) -> PathBuf {
        self.state_dir().join(format!("{}.holder.json", self.key()))
    }

    pub fn ledger_path(&self) -> PathBuf {
        self.state_dir().join(format!("{}.jsonl", self.family_key()))
    }

    pub fn staging_dir(&self) -> PathBuf {
        self.state_dir().join("staging")
    }

    /// Whether `file` is a member name of this series.
    pub fn admits(&self, file: &str) -> bool {
        matches!(parse(file), Ok(Some(p)) if self.matches(&p.name, &p.extension)
            && self.rule.accepts(&self.suffix, &p.version.suffix()))
    }

    fn matches(&self, name: &str, extension: &str) -> bool {
        name.to_lowercase() == self.name.to_lowercase() && extension == self.extension
    }

    /// The members in the folder now, oldest first. A missing folder has
    /// none.
    fn candidates(&self) -> Result<Vec<Version>, Error> {
        Ok(list(&self.dir)
            .map_err(Error::io("list", &self.dir))?
            .series
            .into_iter()
            .find(|s| self.matches(&s.name, &s.extension))
            .map(|s| s.versions)
            .unwrap_or_default())
    }
}

/// The workbooks in `dir` now, sorted into series. A missing folder has
/// none.
pub fn list(dir: &Path) -> std::io::Result<Grouping> {
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Grouping::default()),
        Err(e) => return Err(e),
    };
    let mut files = Vec::new();
    for entry in entries {
        let entry = entry?;
        if entry.file_type()?.is_file()
            && let Ok(name) = entry.file_name().into_string()
        {
            files.push(name);
        }
    }
    Ok(group(files.iter().map(String::as_str)))
}

#[cfg(test)]
mod tests {
    //! The first four tests are `xldif`'s `series` grouping cases, copied
    //! as the shared cases for the stamp rule, with `.xlsb` added.

    use super::*;

    fn names(g: &Grouping) -> Vec<(String, Vec<&str>)> {
        g.series
            .iter()
            .map(|s| (format!("{}.{}", s.name, s.extension), s.versions.iter().map(|v| v.file.as_str()).collect()))
            .collect()
    }

    #[test]
    fn groups_by_the_name_before_the_stamp_and_orders_by_stamp() {
        let g = group([
            "DCF_261123_1102.xlsx",
            "DCF_261120_1637.xlsx",
            "DCF_261123_1115_review.xlsx",
            "FS (Q3)_261123_1112.XLSX",
            "DCF_261124_0918.xlsm",
            "DCF_261125_1010.xlsb",
            "notes.txt",
            "chart.png",
        ]);
        assert_eq!(
            names(&g),
            [
                ("DCF.xlsb".into(), vec!["DCF_261125_1010.xlsb"]),
                ("DCF.xlsm".into(), vec!["DCF_261124_0918.xlsm"]),
                (
                    "DCF.xlsx".into(),
                    vec!["DCF_261120_1637.xlsx", "DCF_261123_1102.xlsx", "DCF_261123_1115_review.xlsx"]
                ),
                ("FS (Q3).xlsx".into(), vec!["FS (Q3)_261123_1112.XLSX"]),
            ]
        );
        assert!(g.skipped.is_empty());
    }

    #[test]
    fn lists_lock_files_and_unstamped_workbooks_as_skipped() {
        let g = group([
            "~$DCF_261126_0953.xlsx",
            "~$DCF_261126_0953.xlsb",
            "template.xlsx",
            "DCF_261399_1200.xlsx",
            "_261123_1102.xlsx",
        ]);
        assert!(g.series.is_empty());
        let skipped: Vec<(&str, SkipReason)> = g.skipped.iter().map(|s| (s.file.as_str(), s.reason)).collect();
        assert_eq!(
            skipped,
            [
                ("DCF_261399_1200.xlsx", SkipReason::NoStamp),
                ("_261123_1102.xlsx", SkipReason::NoStamp),
                ("template.xlsx", SkipReason::NoStamp),
                ("~$DCF_261126_0953.xlsb", SkipReason::LockFile),
                ("~$DCF_261126_0953.xlsx", SkipReason::LockFile),
            ]
        );
    }

    #[test]
    fn names_differing_only_in_case_are_one_series() {
        let g = group(["DCF_261121_0900.xlsx", "dcf_261120_1637.xlsx"]);
        assert_eq!(names(&g).len(), 1);
        assert_eq!(g.series[0].versions[0].file, "dcf_261120_1637.xlsx");
    }

    #[test]
    fn the_last_stamp_in_a_name_is_the_version() {
        let g = group(["Plan_260101_0900_261123_1102.xlsx"]);
        assert_eq!(g.series[0].name, "Plan_260101_0900");
        assert_eq!(g.series[0].versions[0].stamp.to_string(), "261123_1102");
    }

    #[test]
    fn the_next_name_replaces_only_the_stamp() {
        let g = group(["Lead_261210_1600_review.xlsx", "리드 (Q3) 검토_261210_1600.XLSB", "a_b_261210_1600.xlsm"]);
        let next = Stamp::parse("261210", "1642").unwrap();
        let renamed: Vec<String> = g.series.iter().map(|s| s.versions[0].with_stamp(next)).collect();
        assert_eq!(
            renamed,
            ["Lead_261210_1642_review.xlsx", "a_b_261210_1642.xlsm", "리드 (Q3) 검토_261210_1642.XLSB"]
        );
    }

    #[test]
    fn a_path_names_its_series_whether_or_not_it_exists() {
        let s = SeriesRef::from_path(Path::new(r"C:\work\Lead_261210_1600.xlsx")).unwrap();
        assert_eq!((s.dir(), s.key().as_str()), (Path::new(r"C:\work"), "lead.xlsx"));
        assert_eq!(SeriesRef::from_path(Path::new(r"C:\work\LEAD_261210_1600.xlsx")).unwrap().key(), "lead.xlsx");
        assert!(s.admits("lead_261211_0900.xlsx"));
        assert!(!s.admits("Lead_261211_0900.xlsm") && !s.admits("~$Lead_261210_1600.xlsx"));
        for bad in [r"C:\work\Lead.xlsx", r"C:\work\Lead_261210_1600.csv", r"C:\work\~$Lead_261210_1600.xlsx"] {
            assert_eq!(SeriesRef::from_path(Path::new(bad)).unwrap_err(), NotASeries::NotStamped, "{bad}");
        }
    }

    #[test]
    fn split_series_keep_their_lock_key_and_family_ledger() {
        let mut s = SeriesRef::from_path(Path::new(r"C:\work\Lead_261210_1600_Review.XLSX")).unwrap();
        s.rule = Rule::Split;
        // SHA-256 of b"lead.xlsx\0_review", shared with earlier writers.
        assert_eq!(s.key(), "split-5a419d1acac035968f96ffb170129f8430d364bcdcb008be7acca3fbbb83b42d");
        assert_eq!(s.ledger_path(), Path::new(r"C:\work\.xllock\lead.xlsx.jsonl"));
    }

    #[test]
    fn reserved_device_names_are_refused() {
        for name in ["NUL", "nul", "CON", "Prn", "AUX", "COM1", "com0", "LPT9", "COM\u{b9}", "com\u{b2}", "LPT\u{b3}"] {
            let path = format!(r"C:\work\{name}_261210_1600.xlsx");
            assert_eq!(SeriesRef::from_path(Path::new(&path)).unwrap_err(), NotASeries::ReservedName, "{name}");
        }
        for name in ["NULL", "CONSOLE", "COM10", "LPT", "COMA", "COM\u{2074}", "COM1\u{b9}", "Lead_NUL"] {
            let path = format!(r"C:\work\{name}_261210_1600.xlsx");
            assert!(SeriesRef::from_path(Path::new(&path)).is_ok(), "{name}");
        }
    }
}
