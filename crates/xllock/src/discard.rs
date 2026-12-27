//! Recheck the two copies while denying writes and renames. The caller
//! establishes directory containment, ownership and the recovery policy.

use std::fs::{File, OpenOptions};
use std::io;
use std::os::windows::fs::{MetadataExt as _, OpenOptionsExt as _};
use std::path::Path;
use std::time::{Duration, Instant};

use crate::Digest;
use crate::activity::REPARSE_POINT;

const OPEN_REPARSE_POINT: u32 = 0x0020_0000;
const GENERIC_READ: u32 = 0x8000_0000;
const DELETE: u32 = 0x0001_0000;

fn ordinary(file: &File) -> io::Result<bool> {
    let meta = file.metadata()?;
    Ok(meta.is_file()
        && meta.len() > 0
        && meta.file_attributes() & REPARSE_POINT == 0
        && xllock_file::single_link(file)?)
}

struct TimedReader<'a>(&'a File, Option<Instant>);
impl io::Read for TimedReader<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.1.is_some_and(|deadline| Instant::now() >= deadline) {
            return Err(io::ErrorKind::TimedOut.into());
        }
        self.0.read(buf)
    }
}

/// Hold the exact staged file exclusively through the final timestamp
/// check and deletion. A concurrent save restarts the retention period.
pub(crate) fn aged(path: &Path, observed: &std::fs::Metadata, age: Duration, apply: bool) -> io::Result<bool> {
    let access = if apply { GENERIC_READ | DELETE } else { GENERIC_READ };
    let file = OpenOptions::new().access_mode(access).share_mode(0).custom_flags(OPEN_REPARSE_POINT).open(path)?;
    let m = file.metadata()?;
    if !ordinary(&file)?
        || m.len() != observed.len()
        || m.created()? != observed.created()?
        || m.modified()? != observed.modified()?
        || !m.modified()?.max(m.created()?).elapsed().is_ok_and(|d| d >= age)
    {
        return Ok(false);
    }
    if apply {
        xllock_file::delete_on_close(&file)?;
    }
    Ok(true)
}

pub(crate) fn verify(
    staged: &Path,
    survivor: &Path,
    expected: Digest,
    apply: bool,
    deadline: Option<Instant>,
) -> io::Result<bool> {
    // Declare the survivor first so it remains protected until after the
    // staged handle closes. Exclusive opens also reject aliased file names.
    let mut options = OpenOptions::new();
    options.read(true).share_mode(0).custom_flags(OPEN_REPARSE_POINT);
    let keep = options.open(survivor)?;
    if apply {
        options.access_mode(GENERIC_READ | DELETE);
    }
    let copy = options.open(staged)?;
    if !ordinary(&keep)?
        || !ordinary(&copy)?
        || keep.metadata()?.len() != copy.metadata()?.len()
        || Digest::of_reader(TimedReader(&keep, deadline))? != expected
        || Digest::of_reader(TimedReader(&copy, deadline))? != expected
    {
        return Ok(false);
    }
    if apply {
        xllock_file::delete_on_close(&copy)?;
    }
    Ok(true)
}

#[cfg(test)]
fn matches(staged: &Path, survivor: &Path, expected: Digest) -> io::Result<bool> {
    verify(staged, survivor, expected, false, None)
}

pub(crate) fn duplicate(staged: &Path, survivor: &Path, expected: Digest) -> io::Result<bool> {
    verify(staged, survivor, expected, true, None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn preview_and_apply_recheck_both_files_under_exclusive_handles() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.tmp/discard");
        fs::create_dir_all(&root).unwrap();
        let dir = root.join(format!("{}-{}", std::process::id(), jiff::Timestamp::now().as_nanosecond()));
        fs::create_dir(&dir).unwrap();
        let a = dir.join("staged.xlsx");
        let b = dir.join("survivor.xlsx");
        let alias = dir.join("alias.xlsx");
        let expected = Digest::of_reader(&b"same"[..]).unwrap();
        for path in [&a, &b] {
            fs::write(path, "same").unwrap();
        }
        assert!(matches(&a, &b, expected).unwrap());
        assert!(a.exists());
        assert!(duplicate(&a, &a, expected).is_err());
        for path in [&a, &b] {
            let held = File::open(path).unwrap();
            assert!(duplicate(&a, &b, expected).is_err());
            drop(held);
            fs::hard_link(path, &alias).unwrap();
            assert!(!duplicate(&a, &b, expected).unwrap());
            fs::remove_file(&alias).unwrap();
            fs::write(path, "edit").unwrap();
            assert!(!duplicate(&a, &b, expected).unwrap());
            assert_eq!(fs::read(path).unwrap(), b"edit");
            fs::write(path, "same").unwrap();
        }
        assert!(duplicate(&a, &b, expected).unwrap());
        assert!(!a.exists());
        assert_eq!(fs::read(&b).unwrap(), b"same");
        fs::remove_file(b).unwrap();
        fs::remove_dir(dir).unwrap();
    }
}
