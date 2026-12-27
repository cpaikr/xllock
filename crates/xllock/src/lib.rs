//! Rules for letting one writer at a time save the next version of a
//! timestamp-versioned workbook series (`Lead_261210_1600.xlsx`).
//!
//! This crate decides which files form a series, which is the base, what
//! the next name is, whether a member is open elsewhere, and it holds the
//! lock, writes the holder record and ledger, and publishes the staged
//! output. It never starts a process: the caller runs the child between
//! [`run::begin`] and [`run::Prepared::finish`]. It never parses, modifies,
//! or deletes a series member. Only verified redundant staging copies can be discarded.

#[cfg(not(windows))]
compile_error!("xllock supports Windows only: it relies on Windows sharing modes and mandatory file locks");

pub mod activity;
pub mod audit;
pub mod cleanup;
pub mod digest;
mod discard;
pub mod error;
mod indicator;
pub mod ledger;
pub mod lock;
pub mod probe;
pub mod run;
pub mod series;
pub mod stamp;
pub mod status;

pub use digest::Digest;
pub use error::{Error, ErrorCode};

/// Something the caller should know that does not change the outcome.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notice {
    pub code: &'static str,
    pub message: String,
}

/// The notice for a newest member that a ledger with run entries does not
/// know: it was saved outside xllock, usually by the person. Refusals are
/// not runs and do not count.
fn unrecorded_newest(lines: &[ledger::Line], newest: &str, digest: Digest) -> Option<Notice> {
    let mut runs = lines.iter().filter_map(ledger::Line::run).peekable();
    (runs.peek().is_some() && !runs.any(|e| e.published(newest, digest))).then(|| Notice {
        code: "unrecorded_newest",
        message: format!("{newest} was not saved through xllock; it is used as the newest version"),
    })
}

/// One notice per Explorer edit that ended unpublished and is unresolved.
fn unpublished_notices(edits: &[ledger::UnpublishedEdit]) -> impl Iterator<Item = Notice> + '_ {
    edits.iter().map(|e| Notice {
        code: "unpublished_edit",
        message: format!(
            "a person's Excel edit of {} ended unpublished, so the latest version may lack their changes: {}. Once it is \
             closed, compare it with {}, tell the person, and when it is included or declined pass --resolves {} to \
             xllock run",
            e.base,
            e.staged.display(),
            e.base,
            e.run_id
        ),
    })
}

/// Whether a read failed because another program holds the file open
/// without read sharing (sharing or lock violation).
fn held_open(e: &std::io::Error) -> bool {
    matches!(e.raw_os_error(), Some(32 | 33))
}

/// How many leading bytes of an older member the size of the newest are
/// compared before it is hashed. A copy agrees there; different workbooks
/// almost always differ within it, so most are never read in full.
const PREFIX: u64 = 64 << 10;

fn read_prefix(path: &std::path::Path) -> std::io::Result<Vec<u8>> {
    use std::io::Read as _;
    let mut bytes = Vec::new();
    std::fs::File::open(path)?.take(PREFIX).read_to_end(&mut bytes)?;
    Ok(bytes)
}

/// The older members byte-identical to the newest (the last of `members`),
/// by file name. `sizes` are the probe's, aligned with `members`; a member
/// the probe could not size is sized from its metadata. Only members of the
/// newest's size whose first bytes match are hashed. One that another
/// program holds open without read sharing cannot be compared and is passed
/// over.
fn duplicates_of(
    dir: &std::path::Path,
    members: &[series::Version],
    sizes: &[Option<u64>],
    newest_digest: Digest,
) -> Result<Vec<String>, Error> {
    let size = |member: &series::Version, probed: Option<u64>| -> Result<u64, Error> {
        let path = dir.join(&member.file);
        probed.map_or_else(|| Ok(std::fs::metadata(&path).map_err(Error::io("read", &path))?.len()), Ok)
    };
    let (newest, older) = members.split_last().expect("a series has a newest member");
    let newest_path = dir.join(&newest.file);
    let len = size(newest, sizes[older.len()])?;
    let mut newest_prefix = None;
    let mut out = Vec::new();
    for (member, probed) in older.iter().zip(sizes) {
        if size(member, *probed)? != len {
            continue;
        }
        let newest_prefix = match &newest_prefix {
            Some(prefix) => prefix,
            None => newest_prefix.insert(read_prefix(&newest_path).map_err(Error::io("read", &newest_path))?),
        };
        let path = dir.join(&member.file);
        match read_prefix(&path) {
            Ok(prefix) if prefix != *newest_prefix => continue,
            Ok(_) => {}
            Err(e) if held_open(&e) => continue,
            Err(e) => return Err(Error::io("read", path)(e)),
        }
        match Digest::of_file(&path) {
            Ok(digest) if digest == newest_digest => out.push(member.file.clone()),
            Ok(_) => {}
            Err(e) if held_open(&e) => {}
            Err(e) => return Err(Error::io("hash", path)(e)),
        }
    }
    Ok(out)
}

/// What probing every member found.
struct Probed {
    /// Members open for editing elsewhere, with their owners when named.
    open: Vec<error::OpenMember>,
    /// Aligned with the members: the size of each one nobody else holds.
    sizes: Vec<Option<u64>>,
}

/// Probes every member, one after another; every one is probed, because
/// any version open elsewhere refuses a run. (Probing on eight threads was
/// measured no faster: 150 probes took 13-19 ms either way.)
fn open_members(dir: &std::path::Path, members: &[series::Version]) -> Result<Probed, Error> {
    let mut probed = Probed { open: Vec::new(), sizes: Vec::with_capacity(members.len()) };
    for member in members {
        let path = dir.join(&member.file);
        match probe::probe(&path).map_err(Error::io("probe", &path))? {
            probe::Probe::Open => {
                probed.open.push(error::OpenMember { file: member.file.clone(), owner: probe::owner(&path) });
                probed.sizes.push(None);
            }
            probe::Probe::Closed { len } => probed.sizes.push(Some(len)),
            probe::Probe::Missing => probed.sizes.push(None),
        }
    }
    Ok(probed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_duplicate_is_byte_identical_beyond_the_compared_prefix() {
        let dir = std::env::temp_dir().join(format!("xllock-dup-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let len = usize::try_from(PREFIX).unwrap() + 1000;
        let newest = vec![7u8; len];
        let mut late_difference = newest.clone();
        late_difference[len - 1] = 8;
        let mut early_difference = newest.clone();
        early_difference[0] = 8;
        for (name, bytes) in [
            ("Lead_261201_0900.xlsx", &newest),
            ("Lead_261201_0901.xlsx", &late_difference),
            ("Lead_261201_0902.xlsx", &early_difference),
            ("Lead_261201_0903.xlsx", &newest[..len - 1].to_vec()),
            ("Lead_261201_0904.xlsx", &newest),
        ] {
            std::fs::write(dir.join(name), bytes).unwrap();
        }
        let members = series::SeriesRef::from_path(&dir.join("Lead_261201_0900.xlsx")).unwrap().members().unwrap();
        let probed = open_members(&dir, &members).unwrap();
        assert_eq!(probed.sizes.iter().filter(|s| s.is_some()).count(), 5);
        let digest = Digest::of_file(&dir.join("Lead_261201_0904.xlsx")).unwrap();
        let found = duplicates_of(&dir, &members, &probed.sizes, digest);
        // Without probe sizes, every size comes from metadata instead.
        let from_metadata = duplicates_of(&dir, &members, &[None; 5], digest);
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(found.unwrap(), ["Lead_261201_0900.xlsx"]);
        assert_eq!(from_metadata.unwrap(), ["Lead_261201_0900.xlsx"]);
    }
}
