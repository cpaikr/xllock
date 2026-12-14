//! Whether a member is open for editing in another program, and who.

use std::fs::OpenOptions;
use std::io::Read as _;
use std::os::windows::fs::OpenOptionsExt as _;
use std::path::Path;

/// `ERROR_SHARING_VIOLATION`.
const SHARING_VIOLATION: i32 = 32;
const FILE_SHARE_READ: u32 = 1;
const FILE_SHARE_WRITE: u32 = 2;
const FILE_SHARE_DELETE: u32 = 4;

/// What the sharing probe found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Probe {
    /// Another program holds the file open.
    Open,
    /// Nobody else holds it; its size, read from the probe's own handle.
    Closed {
        len: u64,
    },
    Missing,
}

/// Opens `path` for read with no sharing. A sharing violation means some
/// program holds it open, as Excel does a workbook it has open for editing.
/// A read-only open in Excel holds no handle and is not caught.
pub fn probe(path: &Path) -> std::io::Result<Probe> {
    match OpenOptions::new().read(true).share_mode(0).open(path) {
        Ok(file) => Ok(Probe::Closed { len: file.metadata()?.len() }),
        Err(e) if e.raw_os_error() == Some(SHARING_VIOLATION) => Ok(Probe::Open),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Probe::Missing),
        Err(e) => Err(e),
    }
}

/// True when [`probe`] finds `path` open in another program. A file that
/// does not exist is not open.
pub fn open_elsewhere(path: &Path) -> std::io::Result<bool> {
    probe(path).map(|p| p == Probe::Open)
}

/// The user name in Excel's owner file `~$<file>` beside `path`, if there is
/// one and its name is plain ASCII. Only reported, never decisive: an owner
/// file can outlive its Excel when a machine or network drops.
///
/// Excel holds the owner file open, so it is read with read, write, and
/// delete sharing. Its first byte is the length of the user name that
/// follows (observed in M0). The name is in the ANSI code page; the rest of
/// the layout is not verified, so a name that is not ASCII is not decoded.
pub fn owner(path: &Path) -> Option<String> {
    let file = path.file_name()?.to_str()?;
    let owner_path = path.with_file_name(format!("~${file}"));
    let mut bytes = Vec::new();
    OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
        .open(owner_path)
        .ok()?
        .take(4096)
        .read_to_end(&mut bytes)
        .ok()?;
    owner_name(&bytes)
}

fn owner_name(bytes: &[u8]) -> Option<String> {
    let n = usize::from(*bytes.first()?);
    let name = bytes.get(1..=n)?;
    (n > 0 && name.iter().all(|b| b.is_ascii_graphic() || *b == b' '))
        .then(|| String::from_utf8_lossy(name).trim().to_owned())
        .filter(|s| !s.is_empty())
}

#[cfg(test)]
mod tests {
    use super::owner_name;

    #[test]
    fn reads_an_ascii_name_after_its_length() {
        let mut bytes = vec![b' '; 165];
        bytes[0] = 9;
        bytes[1..10].copy_from_slice(b"Test User");
        assert_eq!(owner_name(&bytes).as_deref(), Some("Test User"));
        // A name in a non-ASCII code page is not decoded.
        assert_eq!(owner_name(&[2, 0xb1, 0xe8, b' ']), None);
        assert_eq!(owner_name(&[0, b' ']), None);
        assert_eq!(owner_name(&[9, b'a']), None);
        assert_eq!(owner_name(&[]), None);
    }
}
