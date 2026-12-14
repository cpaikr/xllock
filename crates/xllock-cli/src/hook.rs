//! `xllock hook`: the check a post-command hook runs after every shell
//! command, so it is built for cost and deliberately outside the JSON
//! contract.
//!
//! The root is the current folder. Clean, or anything going wrong (an
//! internal error, a folder or cache that cannot be read, the deadline):
//! nothing printed, exit status 0, so a hook never breaks or delays a
//! session. A member saved outside xllock that no earlier `hook` in this
//! root reported: one plain-text paragraph on stderr, exit status 2. stdin
//! is never read.
//!
//! A cache per root under the system temp folder,
//! `%TEMP%\xllock\hook-<hash>.json`, holds the folders with a `.xllock/`
//! folder and the unrecorded members already remembered. The folder list is
//! rebuilt by a bounded walk only when the cache is missing or older than
//! the TTL; otherwise a call lists only the cached folders and reads their
//! ledgers' tails. The first call in a root remembers what it finds without
//! reporting it. Every session in the root shares the cache; it is replaced
//! whole by a rename, so a lost update can at worst report a file again.

use std::collections::{BTreeMap, BTreeSet};
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};
use xllock::audit::{self, Limits, Reading};

/// Overrides the TTL, in whole seconds; `0` walks on every call.
pub const TTL_VARIABLE: &str = "XLLOCK_HOOK_TTL_SECONDS";
const DEFAULT_TTL: Duration = Duration::from_secs(10 * 60);
/// A walk stops listing folders after this long and is retried after the
/// next TTL; what it found is kept.
const WALK_BUDGET: Duration = Duration::from_secs(2);
/// After this long xllock exits silently, whatever the check is waiting on.
const DEADLINE: Duration = Duration::from_secs(3);
const CACHE_VERSION: u32 = 1;
/// Files named in one message at most.
const MAX_NAMED: usize = 10;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Cache {
    version: u32,
    /// The canonical root, lowercase: the key the file name is hashed from.
    root: String,
    /// When the folder list was walked, in milliseconds since the Unix epoch.
    walked_at_ms: u64,
    /// Whether that walk listed every folder: none was past its limits or
    /// could not be read.
    complete: bool,
    /// Folders under the root that have a `.xllock/` folder.
    folders: Vec<PathBuf>,
    /// Folders whose unrecorded members are still to be remembered without
    /// being reported, because no call has read them since they were found:
    /// all of them after a first walk, and after an incomplete walk the ones
    /// a later walk found, which may just have been out of reach.
    #[serde(default)]
    baseline: BTreeSet<PathBuf>,
    /// The unrecorded members remembered so far, by folder, as lowercase
    /// file names.
    seen: BTreeMap<PathBuf, BTreeSet<String>>,
}

/// Runs the check on its own thread and waits for it at most [`DEADLINE`],
/// so a stalled file system cannot hold the session: past the deadline
/// xllock exits and the thread with it. A panic is silenced and is a clean
/// exit.
pub fn run() -> ExitCode {
    crate::silence_panics();
    let (sender, receiver) = std::sync::mpsc::channel();
    let spawned = std::thread::Builder::new().spawn(move || {
        let _ = sender.send(check());
    });
    if spawned.is_err() {
        return ExitCode::SUCCESS;
    }
    match receiver.recv_timeout(DEADLINE) {
        Ok(Some(message)) => {
            let mut err = std::io::stderr().lock();
            let _ = err.write_all(message.as_bytes()).and_then(|()| err.flush());
            ExitCode::from(2)
        }
        _ => ExitCode::SUCCESS,
    }
}

fn ttl() -> Duration {
    std::env::var(TTL_VARIABLE).ok().and_then(|v| v.trim().parse().ok()).map_or(DEFAULT_TTL, Duration::from_secs)
}

fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

/// `%TEMP%\xllock\hook-<first 16 hex digits of the key's SHA-256>.json`.
fn cache_path(key: &str) -> PathBuf {
    let digest = Sha256::digest(key.as_bytes());
    let head = u64::from_be_bytes(digest[..8].try_into().expect("a SHA-256 has 32 bytes"));
    std::env::temp_dir().join("xllock").join(format!("hook-{head:016x}.json"))
}

/// `Ok(None)` when there is no usable cache: missing, unparsable, of
/// another version, or of another root (a hash collision). `Err` when it
/// exists but cannot be read now, which is not a reason to start over.
fn read_cache(path: &Path, key: &str) -> Result<Option<Cache>, ()> {
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(()),
    };
    Ok(serde_json::from_slice::<Cache>(&bytes).ok().filter(|c| c.version == CACHE_VERSION && c.root == key))
}

/// Replaces the cache whole: written beside it under this process's name,
/// then renamed over it. A failure leaves the old cache, or none.
fn write_cache(path: &Path, cache: &Cache) {
    let Some(dir) = path.parent() else { return };
    let mut temporary = path.as_os_str().to_owned();
    temporary.push(format!(".{}.tmp", std::process::id()));
    let temporary = PathBuf::from(temporary);
    let written = std::fs::create_dir_all(dir)
        .and_then(|()| serde_json::to_vec(cache).map_err(std::io::Error::other))
        .and_then(|bytes| std::fs::write(&temporary, bytes))
        .and_then(|()| std::fs::rename(&temporary, path));
    if written.is_err() {
        let _ = std::fs::remove_file(&temporary);
    }
}

/// `path` without the `\\?\` prefix `canonicalize` adds, as people and
/// other programs spell it.
fn plain(path: PathBuf) -> PathBuf {
    let Some(text) = path.to_str() else { return path };
    if let Some(share) = text.strip_prefix(r"\\?\UNC\") {
        return PathBuf::from(format!(r"\\{share}"));
    }
    match text.strip_prefix(r"\\?\") {
        Some(local) if local.as_bytes().get(1) == Some(&b':') => PathBuf::from(local),
        _ => path,
    }
}

/// The message for the members found, or `None` when there is nothing new
/// or anything went wrong.
fn check() -> Option<String> {
    // Sessions name one folder with different spellings. The walk starts
    // from the canonical path, so every folder in the cache is spelled one
    // way, and that path in lowercase is the cache's key.
    let current = std::env::current_dir().ok()?;
    let root = std::fs::canonicalize(&current).map_or(current, plain);
    let key = root.to_string_lossy().to_lowercase();
    let path = cache_path(&key);
    let previous = read_cache(&path, &key).ok()?;
    let now = now_ms();
    let fresh = previous
        .as_ref()
        .is_some_and(|c| now.checked_sub(c.walked_at_ms).is_some_and(|age| u128::from(age) < ttl().as_millis()));

    let mut cache = match previous {
        Some(cache) if fresh => cache,
        previous => {
            let deadline = Instant::now().checked_add(WALK_BUDGET);
            let walk = audit::walk(&root, Limits { max_depth: Limits::DEFAULT_DEPTH, deadline });
            let mut folders = walk.folders;
            let mut baseline = previous.as_ref().map(|c| c.baseline.clone()).unwrap_or_default();
            match &previous {
                None => baseline.extend(folders.iter().cloned()),
                Some(c) if !c.complete => {
                    baseline.extend(folders.iter().filter(|f| !c.folders.contains(f)).cloned());
                }
                Some(_) => {}
            }
            // A folder found before stays while its `.xllock/` is there,
            // though this walk could not list it or did not reach it, so
            // what it remembers is not lost and reported again.
            for folder in previous.iter().flat_map(|c| &c.folders) {
                if !folders.contains(folder) && folder.join(".xllock").is_dir() {
                    folders.push(folder.clone());
                }
            }
            baseline.retain(|f| folders.contains(f));
            let cache = Cache {
                version: CACHE_VERSION,
                root: key,
                walked_at_ms: now,
                complete: !walk.truncated && walk.unreadable == 0,
                folders,
                baseline,
                seen: previous.map(|c| c.seen).unwrap_or_default(),
            };
            // Saved before the folders are read, so a call that reaches the
            // deadline after a long walk does not walk again next time.
            write_cache(&path, &cache);
            cache
        }
    };

    let mut found = Vec::new();
    let mut seen = BTreeMap::new();
    let mut baseline = cache.baseline.clone();
    for folder in &cache.folders {
        let remembered = cache.seen.get(folder);
        let Ok(series) = audit::managed_in(folder, Reading::Tail) else {
            // Unreadable for now: what it had stays remembered, so it is
            // not reported again once it can be read, and a folder still to
            // be baselined stays so.
            if let Some(remembered) = remembered {
                seen.insert(folder.clone(), remembered.clone());
            }
            continue;
        };
        let silent = baseline.remove(folder);
        let mut names = BTreeSet::new();
        for file in series.iter().flat_map(|s| &s.unrecorded) {
            let name = file.to_lowercase();
            if !silent && !remembered.is_some_and(|r| r.contains(&name)) {
                found.push(folder.join(file));
            }
            names.insert(name);
        }
        if !names.is_empty() {
            seen.insert(folder.clone(), names);
        }
    }
    if seen != cache.seen || baseline != cache.baseline {
        cache.seen = seen;
        cache.baseline = baseline;
        write_cache(&path, &cache);
    }
    (!found.is_empty()).then(|| message(&found))
}

fn message(found: &[PathBuf]) -> String {
    let mut named: Vec<String> = found.iter().take(MAX_NAMED).map(|p| p.display().to_string()).collect();
    if found.len() > MAX_NAMED {
        named.push(format!("{} more", found.len() - MAX_NAMED));
    }
    let (list, verb, it) = match named.as_slice() {
        [one] => (one.clone(), "was", "it"),
        [rest @ .., last] => (format!("{} and {last}", rest.join(", ")), "were", "them"),
        [] => unreachable!("called with at least one file"),
    };
    format!(
        "xllock: {list} {verb} saved outside xllock. If this session saved {it}, redo the write with \
         `xllock run` (see the xllock skill) and tell the user; do not delete {it}. If this session did not, \
         ignore this.\n"
    )
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    #[test]
    fn canonical_paths_lose_their_verbatim_prefix() {
        use super::plain;
        assert_eq!(plain(PathBuf::from(r"\\?\C:\work\deal")), PathBuf::from(r"C:\work\deal"));
        assert_eq!(plain(PathBuf::from(r"\\?\UNC\server\share\deal")), PathBuf::from(r"\\server\share\deal"));
        assert_eq!(plain(PathBuf::from(r"\\?\Volume{x}\deal")), PathBuf::from(r"\\?\Volume{x}\deal"));
        assert_eq!(plain(PathBuf::from(r"C:\work")), PathBuf::from(r"C:\work"));
    }

    #[test]
    fn the_message_names_each_file_and_says_what_to_do() {
        let one = super::message(&[PathBuf::from(r"C:\work\Lead_261210_1700.xlsx")]);
        assert_eq!(
            one,
            "xllock: C:\\work\\Lead_261210_1700.xlsx was saved outside xllock. If this session saved it, redo \
             the write with `xllock run` (see the xllock skill) and tell the user; do not delete it. If this \
             session did not, ignore this.\n"
        );
        assert!(one.is_ascii());
        let many: Vec<PathBuf> = (0..12).map(|i| PathBuf::from(format!(r"C:\w\Lead_261210_17{i:02}.xlsx"))).collect();
        let text = super::message(&many);
        assert!(text.contains(r"Lead_261210_1708.xlsx, C:\w\Lead_261210_1709.xlsx and 2 more were saved"), "{text}");
        assert!(text.contains("saved them") && text.contains("delete them"), "{text}");
    }
}
