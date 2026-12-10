//! Rules for letting one writer at a time save the next version of a
//! timestamp-versioned workbook series (`Lead_261210_1600.xlsx`).
//!
//! This crate decides which files form a series, which is the base, what
//! the next name is, whether a member is open elsewhere, and it holds the
//! lock, writes the holder record and ledger, and publishes the staged
//! output. It never starts a process: the caller runs the child between
//! [`run::begin`] and [`run::Prepared::finish`]. It never parses, modifies,
//! or deletes a workbook.

#[cfg(not(windows))]
compile_error!("xllock supports Windows only: it relies on Windows sharing modes and mandatory file locks");

pub mod digest;
pub mod error;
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

/// The notice for a newest member that a non-empty ledger does not know:
/// it was saved outside xllock, usually by the person.
fn unrecorded_newest(entries: &[ledger::Entry], newest: &str, digest: Digest) -> Option<Notice> {
    (!entries.is_empty() && !entries.iter().any(|e| e.published(newest, digest))).then(|| Notice {
        code: "unrecorded_newest",
        message: format!("{newest} was not saved through xllock; it is used as the newest version"),
    })
}

/// Whether a read failed because another program holds the file open
/// without read sharing (sharing or lock violation).
fn held_open(e: &std::io::Error) -> bool {
    matches!(e.raw_os_error(), Some(32 | 33))
}

/// The older members byte-identical to `newest`, by file name. Only members
/// of the same size are hashed; one that another program holds open without
/// read sharing cannot be compared and is passed over.
fn duplicates_of(
    dir: &std::path::Path,
    newest: &series::Version,
    newest_digest: Digest,
    older: &[series::Version],
) -> Result<Vec<String>, Error> {
    let newest_path = dir.join(&newest.file);
    let len = std::fs::metadata(&newest_path).map_err(Error::io("read", &newest_path))?.len();
    let mut out = Vec::new();
    for member in older {
        let path = dir.join(&member.file);
        let same_size = std::fs::metadata(&path).map_err(Error::io("read", &path))?.len() == len;
        if !same_size {
            continue;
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

/// Members open for editing elsewhere, with their owners when named.
fn open_members(dir: &std::path::Path, members: &[series::Version]) -> Result<Vec<error::OpenMember>, Error> {
    let mut open = Vec::new();
    for member in members {
        let path = dir.join(&member.file);
        if probe::open_elsewhere(&path).map_err(Error::io("probe", &path))? {
            open.push(error::OpenMember { file: member.file.clone(), owner: probe::owner(&path) });
        }
    }
    Ok(open)
}
