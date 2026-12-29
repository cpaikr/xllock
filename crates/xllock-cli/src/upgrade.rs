//! `xllock upgrade`: receipt-managed replacement of a standalone installation.
//!
//! The release installer writes `.xllock-receipt.json` beside the executable.
//! `xllock upgrade` replaces only an executable whose path and bytes match
//! that receipt. It verifies the candidate against the release manifest,
//! `SHA256SUMS`, the archive's entries, and the candidate's own
//! `--version`, then publishes the executable before the receipt. A failure
//! before both are in place restores the previous installation or reports
//! the exact paths that remain. Ported from darty's `upgrade`, reduced to the
//! one Windows target.
//!
//! This is the only command that uses the network, and the only one that
//! writes outside a series' `.xllock/` folder. It never touches a workbook.

use std::fs::{self, File, TryLockError};
use std::io::{Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use flate2::read::GzDecoder;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use xllock::Digest;

use crate::commands::Output;
use crate::envelope::Failure;
use crate::release::{self, Origin, Version};

const RECEIPT_FILE: &str = ".xllock-receipt.json";
const LOCK_FILE: &str = ".xllock-upgrade.lock";
const RECEIPT_SCHEMA_VERSION: u32 = 1;
const EXECUTABLE: &str = "xllock.exe";
const LICENSE_ENTRY: &str = "LICENSE.md";
/// Prefixes of the files an upgrade stages beside the executable; whatever
/// an interrupted upgrade left behind is removed by the next one.
const LEFTOVER_PREFIXES: [&str; 3] = [".xllock-new-", ".xllock-old-", ".xllock-receipt-new-"];
const MAX_RECEIPT_BYTES: u64 = 64 << 10;
const MAX_MANIFEST_BYTES: usize = 64 << 10;
const MAX_CHECKSUMS_BYTES: usize = 64 << 10;
// Release archives are a few megabytes; the bounds leave room for growth
// while stopping a corrupt or hostile response early.
const MAX_ARCHIVE_BYTES: usize = 64 << 20;
const MAX_EXECUTABLE_BYTES: u64 = 128 << 20;
/// Entries a release archive may hold: the executable, the license, and a
/// few files that later releases may add, such as third-party notices.
const MAX_ARCHIVE_ENTRIES: usize = 16;
const METADATA_TIMEOUT: Duration = Duration::from_secs(15);
const ARCHIVE_TIMEOUT: Duration = Duration::from_secs(300);
const STAGED_VERSION_TIMEOUT: Duration = Duration::from_secs(10);
const REINSTALL_HINT: &str = "reinstall with the release installer as the README's Install section describes; it writes the receipt that xllock upgrade requires";

/// Runs `xllock upgrade`, or `xllock upgrade --check` when `check` is set.
pub fn run(check: bool) -> Result<Output, Failure> {
    match upgrade(check) {
        Ok(outcome) => Ok(Output { result: outcome.json(), warnings: Vec::new() }),
        Err(e) => Err(Failure::new(e.code, e.message, e.hint, *e.details, false)),
    }
}

fn upgrade(check: bool) -> Result<Outcome, UpgradeError> {
    let target = release::TARGET.ok_or_else(|| {
        UpgradeError::new(
            "upgrade_unsupported",
            "this build is not a release target, so no release archive can replace it",
            json!({"runningVersion": release::CURRENT_VERSION}),
        )
    })?;
    let running = running_version()?;
    let executable = std::env::current_exe().and_then(fs::canonicalize).map_err(|_| unmanaged(None))?;
    // An unmanaged installation is refused before any file is created beside it.
    let mut installation = Installation::at(executable.clone(), running, target)?;
    // Only a real upgrade changes files. It holds the lock through
    // publication and inspects again under it, since another upgrade may
    // have finished in between.
    let _lock = if check {
        None
    } else {
        let lock = lock_installation(&installation.directory)?;
        installation = Installation::at(executable, running, target)?;
        Some(lock)
    };
    let origin = Origin::from_environment();
    let manifest_url = origin.latest_manifest_url();
    let client = origin.client().map_err(|message| source_unavailable(message, &manifest_url))?;
    let release = latest_release(&client, &manifest_url, target)?;
    let mut outcome = Outcome {
        running,
        latest: release.version,
        target,
        release_url: format!("{}{}", release::RELEASE_PAGE_PREFIX, release.tag),
        executable: installation.receipt.executable.clone(),
        installable: release.entry.is_some(),
        updated: false,
    };
    if release.version <= running || check {
        return Ok(outcome);
    }
    let Some(entry) = &release.entry else {
        return Err(release_invalid(outcome.next_step(), &manifest_url));
    };
    installation.remove_leftovers();
    let candidate = download_verified(&client, &origin, &release, entry)?;
    installation.replace(&candidate, release.version, target)?;
    outcome.updated = true;
    Ok(outcome)
}

/// The version this process upgrades from.
fn running_version() -> Result<Version, UpgradeError> {
    let claimed = release::CURRENT_VERSION.to_owned();
    // Tests run the current build as an older installation.
    #[cfg(debug_assertions)]
    let claimed = std::env::var(release::fixture::RUNNING_VERSION).unwrap_or(claimed);
    Version::parse(&claimed).ok_or_else(|| {
        UpgradeError::new(
            "upgrade_unsupported",
            format!("running version {claimed} is not a stable release version; only release installations upgrade"),
            json!({"runningVersion": claimed}),
        )
    })
}

struct Outcome {
    running: Version,
    latest: Version,
    target: &'static str,
    release_url: String,
    /// The executable as its receipt names it.
    executable: PathBuf,
    /// The latest release has an archive for this target.
    installable: bool,
    updated: bool,
}

impl Outcome {
    fn next_step(&self) -> String {
        if self.installable {
            format!("run xllock upgrade to install xllock {}", self.latest)
        } else {
            format!(
                "xllock {} has no {} archive in its release manifest; keep {} until the release is complete",
                self.latest, self.target, self.running
            )
        }
    }

    fn json(&self) -> Value {
        let update_available = self.latest > self.running;
        json!({
            "runningVersion": self.running,
            "latestVersion": self.latest,
            "installedVersion": if self.updated { self.latest } else { self.running },
            "updateAvailable": update_available,
            "updated": self.updated,
            "distribution": if self.installable { "complete" } else { "incomplete_distribution" },
            "target": self.target,
            "releaseUrl": self.release_url,
            "executable": plain(&self.executable),
            "nextStep": (update_available && !self.updated).then(|| self.next_step()),
        })
    }
}

#[derive(Debug)]
struct UpgradeError {
    code: &'static str,
    message: String,
    hint: Option<String>,
    // Boxed to keep the error small enough to return everywhere.
    details: Box<Value>,
}

impl UpgradeError {
    fn new(code: &'static str, message: impl Into<String>, details: Value) -> Self {
        Self { code, message: message.into(), hint: None, details: Box::new(details) }
    }

    #[must_use]
    fn hint(mut self, hint: impl Into<String>) -> Self {
        self.hint = Some(hint.into());
        self
    }
}

/// A path as people write it: canonical paths carry Windows' `\\?\` prefix.
fn plain(path: &Path) -> String {
    let text = path.display().to_string();
    if let Some(share) = text.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{share}")
    } else {
        text.strip_prefix(r"\\?\").map_or_else(|| text.clone(), str::to_owned)
    }
}

fn path_json(path: &Path) -> Value {
    json!(plain(path))
}

fn unmanaged(executable: Option<&Path>) -> UpgradeError {
    UpgradeError::new(
        "unmanaged_installation",
        format!(
            "this executable has no {RECEIPT_FILE} installation receipt beside it, so xllock upgrade does not manage it"
        ),
        json!({
            "executable": executable.map_or(Value::Null, path_json),
            "receipt": executable.and_then(Path::parent).map_or(Value::Null, |d| path_json(&d.join(RECEIPT_FILE))),
        }),
    )
    .hint(REINSTALL_HINT)
}

fn receipt_mismatch(message: impl Into<String>, executable: &Path, receipt: &Path) -> UpgradeError {
    UpgradeError::new(
        "upgrade_receipt_mismatch",
        message,
        json!({"executable": path_json(executable), "receipt": path_json(receipt)}),
    )
    .hint(REINSTALL_HINT)
}

fn source_unavailable(message: String, url: &str) -> UpgradeError {
    UpgradeError::new("upgrade_source_unavailable", message, json!({"url": url}))
        .hint("check the network connection to github.com and retry later")
}

fn release_invalid(message: impl Into<String>, url: &str) -> UpgradeError {
    UpgradeError::new("upgrade_release_invalid", message, json!({"url": url}))
}

/// A response over its size bound is a broken release, not a transient
/// failure that a retry would fix.
fn fetch_failed(error: release::FetchError, url: &str) -> UpgradeError {
    match error {
        release::FetchError::Unavailable(message) => source_unavailable(message, url),
        release::FetchError::TooLarge(message) => release_invalid(message, url),
    }
}

fn verification_failed(message: impl Into<String>, asset: &str) -> UpgradeError {
    UpgradeError::new("upgrade_verification_failed", message, json!({"asset": asset}))
}

/// The installation is unchanged, or was restored.
fn upgrade_failed(message: impl Into<String>, executable: &Path) -> UpgradeError {
    UpgradeError::new("upgrade_failed", message, json!({"executable": path_json(executable)}))
}

/// The fields `xllock upgrade` reads from a release's `release-manifest.json`.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Manifest {
    version: String,
    tag: String,
    targets: Vec<ManifestTarget>,
}

#[derive(Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ManifestTarget {
    target: String,
    archive: String,
    sha256: String,
}

#[derive(Debug)]
struct Release {
    version: Version,
    tag: String,
    /// This target's archive, absent while the release is incomplete for it.
    entry: Option<ManifestTarget>,
}

fn latest_release(client: &reqwest::blocking::Client, url: &str, target: &str) -> Result<Release, UpgradeError> {
    let body = release::fetch(client, url, MAX_MANIFEST_BYTES, "release manifest", METADATA_TIMEOUT)
        .map_err(|e| fetch_failed(e, url))?
        .ok_or_else(|| release_invalid("no published xllock release provides a release manifest", url))?;
    parse_release(&body, target).map_err(|message| release_invalid(message, url))
}

fn parse_release(body: &[u8], target: &str) -> Result<Release, String> {
    let manifest: Manifest = serde_json::from_slice(body)
        .map_err(|_| "the latest release manifest is not valid release-manifest JSON".to_owned())?;
    let version = Version::parse(&manifest.version)
        .filter(|version| manifest.tag == format!("v{version}"))
        .ok_or_else(|| "the latest release manifest does not name a stable v<version> release".to_owned())?;
    let mut entries = manifest.targets.into_iter().filter(|entry| entry.target == target);
    let entry = entries.next();
    if entries.next().is_some()
        || entry
            .as_ref()
            .is_some_and(|entry| entry.archive != archive_name(version, target) || !is_sha256(&entry.sha256))
    {
        return Err(format!("the latest release manifest does not list exactly one valid {target} archive"));
    }
    Ok(Release { version, tag: manifest.tag, entry })
}

/// Downloads this target's archive and returns its verified executable.
fn download_verified(
    client: &reqwest::blocking::Client,
    origin: &Origin,
    release: &Release,
    entry: &ManifestTarget,
) -> Result<Vec<u8>, UpgradeError> {
    let checksums_url = origin.asset_url(&release.tag, "SHA256SUMS");
    let checksums =
        release::fetch(client, &checksums_url, MAX_CHECKSUMS_BYTES, "release checksum list", METADATA_TIMEOUT)
            .map_err(|e| fetch_failed(e, &checksums_url))?
            .ok_or_else(|| release_invalid("the release has no SHA256SUMS asset", &checksums_url))?;
    let expected =
        checksum_entry(&checksums, &entry.archive).map_err(|message| release_invalid(message, &checksums_url))?;
    if expected != entry.sha256.to_ascii_lowercase() {
        return Err(verification_failed(
            format!("the release manifest and SHA256SUMS disagree about {}", entry.archive),
            &entry.archive,
        ));
    }
    let archive_url = origin.asset_url(&release.tag, &entry.archive);
    let archive = release::fetch(client, &archive_url, MAX_ARCHIVE_BYTES, "release archive", ARCHIVE_TIMEOUT)
        .map_err(|e| fetch_failed(e, &archive_url))?
        .ok_or_else(|| release_invalid(format!("the release has no {} asset", entry.archive), &archive_url))?;
    if sha256_hex(&archive) != expected {
        return Err(verification_failed(
            "the downloaded archive does not match its published SHA-256 checksum; the installation was not changed",
            &entry.archive,
        ));
    }
    executable_from_archive(&archive).ok_or_else(|| {
        verification_failed(
            format!(
                "the release archive must hold one {EXECUTABLE}, one {LICENSE_ENTRY}, and no other executable, in at most {MAX_ARCHIVE_ENTRIES} entries that are all plain top-level regular files"
            ),
            &entry.archive,
        )
    })
}

/// The one digest `SHA256SUMS` lists for `archive` (`<digest>  <name>` lines).
fn checksum_entry(checksums: &[u8], archive: &str) -> Result<String, String> {
    let text = std::str::from_utf8(checksums).map_err(|_| "the release SHA256SUMS is not UTF-8 text".to_owned())?;
    let mut matches = text.lines().filter_map(|line| line.split_once("  ")).filter(|(_, name)| *name == archive);
    match (matches.next(), matches.next()) {
        (Some((digest, _)), None) if is_sha256(digest) => Ok(digest.to_ascii_lowercase()),
        _ => Err(format!("the release SHA256SUMS lacks exactly one valid digest for {archive}")),
    }
}

/// The executable from an archive holding one `xllock.exe` and one
/// `LICENSE.md`.
///
/// Any other entry must be a regular file with a plain top-level name that
/// is not another executable; it is skipped, never extracted or run. This
/// lets a later release add files, such as third-party notices, without
/// breaking `upgrade` in versions already installed. Directories, links, and
/// every other entry type are refused.
fn executable_from_archive(archive: &[u8]) -> Option<Vec<u8>> {
    let decoder = GzDecoder::new(archive).take(2 * MAX_EXECUTABLE_BYTES);
    let mut archive = tar::Archive::new(decoder);
    let mut executable = None;
    let mut license = false;
    // Names as Windows compares them, to refuse entries that differ only in case.
    let mut seen = Vec::new();
    for (index, entry) in archive.entries().ok()?.enumerate() {
        let mut entry = entry.ok()?;
        if index >= MAX_ARCHIVE_ENTRIES || !entry.header().entry_type().is_file() || entry.size() > MAX_EXECUTABLE_BYTES
        {
            return None;
        }
        let name = String::from_utf8(entry.path_bytes().into_owned()).ok()?;
        let folded = name.to_lowercase();
        if !is_plain_name(&name) || seen.contains(&folded) {
            return None;
        }
        if name == EXECUTABLE {
            let mut bytes = Vec::new();
            entry.read_to_end(&mut bytes).ok()?;
            executable = Some(bytes);
        } else if name == LICENSE_ENTRY {
            license = true;
        } else if folded.rsplit_once('.').is_some_and(|(_, extension)| extension == "exe") {
            return None;
        }
        seen.push(folded);
    }
    executable.filter(|bytes| license && !bytes.is_empty())
}

/// A file name that stays in the folder it is extracted to and names no
/// other file on Windows: no path separator, no drive or stream colon, no
/// control character, and no trailing dot or space, which Windows strips
/// (so `.` and `..` are refused too).
fn is_plain_name(name: &str) -> bool {
    !name.is_empty()
        && !name.ends_with(['.', ' '])
        && !name.chars().any(|c| matches!(c, '/' | '\\' | ':') || c.is_control())
}

fn archive_name(version: Version, target: &str) -> String {
    format!("xllock-{version}-{target}.tar.gz")
}

fn is_sha256(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn sha256_hex(bytes: &[u8]) -> String {
    Digest::of_bytes(bytes).to_string()
}

/// The installation receipt the release installer and upgrades write.
#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Receipt {
    schema_version: u32,
    manager: String,
    version: String,
    target: String,
    executable: PathBuf,
    release_repository: String,
    release_tag: String,
    asset_name: String,
    sha256: String,
}

impl Receipt {
    fn new(version: Version, target: &str, executable: PathBuf, sha256: String) -> Self {
        Self {
            schema_version: RECEIPT_SCHEMA_VERSION,
            manager: "standalone".to_owned(),
            version: version.to_string(),
            target: target.to_owned(),
            executable,
            release_repository: release::REPOSITORY.to_owned(),
            release_tag: format!("v{version}"),
            asset_name: archive_name(version, target),
            sha256,
        }
    }
}

/// A standalone installation whose executable matches its receipt.
#[derive(Debug)]
struct Installation {
    /// Canonical path of the installed executable.
    executable: PathBuf,
    /// Canonical installation directory.
    directory: PathBuf,
    receipt_path: PathBuf,
    receipt: Receipt,
}

impl Installation {
    fn at(executable: PathBuf, running: Version, target: &str) -> Result<Self, UpgradeError> {
        let directory = executable.parent().ok_or_else(|| unmanaged(Some(&executable)))?.to_path_buf();
        let receipt_path = directory.join(RECEIPT_FILE);
        let mismatch = |message: &str| receipt_mismatch(message, &executable, &receipt_path);
        let bytes = read_receipt(&receipt_path).map_err(|e| match e {
            ReceiptRead::Missing => unmanaged(Some(&executable)),
            ReceiptRead::Unusable(message) => mismatch(message),
        })?;
        let receipt: Receipt = serde_json::from_slice(&bytes)
            .map_err(|_| mismatch("the installation receipt is not valid receipt JSON"))?;
        let expected = Receipt::new(running, target, receipt.executable.clone(), receipt.sha256.clone());
        if receipt != expected {
            return Err(mismatch(&format!(
                "the installation receipt describes xllock {} for {}, but this is a standalone xllock {running} for {target}",
                receipt.version, receipt.target
            )));
        }
        if fs::canonicalize(&receipt.executable).ok().as_ref() != Some(&executable) {
            return Err(mismatch("the installation receipt names a different executable path"));
        }
        let Some(actual) = file_sha256(&executable) else {
            return Err(mismatch(&format!(
                "the executable could not be read in full for its SHA-256 digest: it is unreadable or exceeds {MAX_EXECUTABLE_BYTES} bytes"
            )));
        };
        if !is_sha256(&receipt.sha256) || actual != receipt.sha256.to_ascii_lowercase() {
            return Err(mismatch("the executable's SHA-256 digest differs from its installation receipt"));
        }
        Ok(Self { executable, directory, receipt_path, receipt })
    }

    /// Stages, verifies, and publishes `executable` with its new receipt.
    fn replace(&self, executable: &[u8], version: Version, target: &str) -> Result<(), UpgradeError> {
        let pid = std::process::id();
        let staged = self.directory.join(format!(".xllock-new-{pid}.exe"));
        let staged_receipt = self.directory.join(format!(".xllock-receipt-new-{pid}.json"));
        let receipt = Receipt::new(version, target, self.receipt.executable.clone(), sha256_hex(executable));
        let result = self
            .stage(&staged, executable, version)
            .and_then(|()| {
                write_new(&staged_receipt, &receipt_json(&receipt)).map_err(|_| {
                    self.failed("could not stage the new installation receipt; the installation was not changed")
                })
            })
            .and_then(|()| self.publish(&staged, &staged_receipt));
        // Publication moves both staged files; anything left behind is unused.
        let _ = fs::remove_file(&staged);
        let _ = fs::remove_file(&staged_receipt);
        result
    }

    fn failed(&self, message: &str) -> UpgradeError {
        upgrade_failed(message, &self.executable)
    }

    fn stage(&self, staged: &Path, executable: &[u8], version: Version) -> Result<(), UpgradeError> {
        write_new(staged, executable).map_err(|_| {
            self.failed("could not stage the new executable beside the installed one; the installation was not changed")
        })?;
        // A shell started by a packaged Windows app can have new files
        // redirected to storage only that app sees; a replacement there
        // would be invisible to every other program.
        if fs::canonicalize(staged).ok().as_deref().and_then(Path::parent) != Some(self.directory.as_path()) {
            return Err(self
                .failed(
                    "the staged executable resolves outside the installation directory, so other programs would not see the replacement; the installation was not changed",
                )
                .hint("run xllock upgrade from an independently started terminal"));
        }
        verify_staged_version(staged, version)
    }

    /// Publishes the executable before the receipt, restoring both on failure.
    fn publish(&self, staged: &Path, staged_receipt: &Path) -> Result<(), UpgradeError> {
        let backup = self.directory.join(format!(".xllock-old-{}.exe", std::process::id()));
        // Windows cannot replace a running image in place, but it can rename
        // it within the same volume.
        fs::rename(&self.executable, &backup).map_err(|_| {
            self.failed("could not set the installed executable aside; the installation was not changed")
        })?;
        if fs::rename(staged, &self.executable).is_err() {
            return Err(self.restore(&backup, "could not move the new executable into place"));
        }
        if fs::rename(staged_receipt, &self.receipt_path).is_err() {
            return Err(self.restore(&backup, "could not move the new installation receipt into place"));
        }
        // Windows cannot delete the running image until this process exits;
        // a later upgrade removes it.
        let _ = fs::remove_file(&backup);
        Ok(())
    }

    /// Moves the set-aside executable back. The receipt is replaced last and
    /// nothing can fail after it, so it never needs restoring.
    fn restore(&self, backup: &Path, cause: &str) -> UpgradeError {
        if fs::rename(backup, &self.executable).is_ok() {
            return self.failed(&format!("{cause}; the previous installation was restored"));
        }
        // The new executable is already in place when only the receipt
        // failed to move; a plain rename onto it would fail.
        let step = if fs::symlink_metadata(&self.executable).is_ok() {
            format!(
                "replace the new executable with the previous one: Move-Item -Force -LiteralPath '{}' -Destination '{}'",
                plain(backup),
                plain(&self.executable)
            )
        } else {
            format!(
                "move the previous executable back: Move-Item -LiteralPath '{}' -Destination '{}'",
                plain(backup),
                plain(&self.executable)
            )
        };
        UpgradeError::new(
            "upgrade_recovery_required",
            format!("{cause}, and the previous executable could not be moved back"),
            json!({"executable": path_json(&self.executable), "backup": path_json(backup)}),
        )
        .hint(format!(
            "to recover, {step}; or reinstall with the release installer as the README's Install section describes"
        ))
    }

    /// Removes files that earlier upgrades left behind.
    ///
    /// Runs under the upgrade lock after the executable matched its receipt,
    /// so staged files and backups are no longer needed. An executable set
    /// aside while it still runs cannot be removed and stays until later.
    fn remove_leftovers(&self) {
        let Ok(entries) = fs::read_dir(&self.directory) else {
            return;
        };
        for entry in entries.flatten() {
            if entry.file_name().to_str().is_some_and(|name| LEFTOVER_PREFIXES.iter().any(|p| name.starts_with(p))) {
                let _ = fs::remove_file(entry.path());
            }
        }
    }
}

/// Excludes concurrent upgrades of one installation; released when dropped
/// or when the process dies.
fn lock_installation(directory: &Path) -> Result<File, UpgradeError> {
    let path = directory.join(LOCK_FILE);
    let file = File::options().create(true).truncate(false).write(true).open(&path);
    match file.map(|file| (file.try_lock(), file)) {
        Ok((Ok(()), file)) => Ok(file),
        Ok((Err(TryLockError::WouldBlock), _)) => Err(UpgradeError::new(
            "upgrade_locked",
            "another xllock upgrade is running for this installation; the installation was not changed",
            json!({"lock": path_json(&path)}),
        )
        .hint("wait for it to finish, then run xllock upgrade --check")),
        Ok((Err(TryLockError::Error(_)), _)) | Err(_) => Err(upgrade_failed(
            "could not lock the installation directory for the upgrade; the installation was not changed",
            &directory.join(EXECUTABLE),
        )),
    }
}

enum ReceiptRead {
    Missing,
    Unusable(&'static str),
}

fn read_receipt(path: &Path) -> Result<Vec<u8>, ReceiptRead> {
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Err(ReceiptRead::Missing),
        Err(_) => return Err(ReceiptRead::Unusable("the installation receipt cannot be read")),
    };
    if !metadata.is_file() || metadata.len() > MAX_RECEIPT_BYTES {
        return Err(ReceiptRead::Unusable("the installation receipt is not a regular file of bounded size"));
    }
    fs::read(path).map_err(|_| ReceiptRead::Unusable("the installation receipt cannot be read"))
}

fn receipt_json(receipt: &Receipt) -> Vec<u8> {
    let mut bytes = serde_json::to_vec(receipt).expect("receipts serialize");
    bytes.push(b'\n');
    bytes
}

/// The SHA-256 of an installed executable; `None` when it cannot be read or
/// exceeds the size bound.
fn file_sha256(path: &Path) -> Option<String> {
    bounded_sha256(File::open(path).ok()?, MAX_EXECUTABLE_BYTES)
}

fn bounded_sha256(reader: impl std::io::Read, max_bytes: u64) -> Option<String> {
    // Read one byte past the limit to distinguish exact fits from oversized files.
    let mut bounded = reader.take(max_bytes + 1);
    let digest = Digest::of_reader(&mut bounded).ok()?;
    (bounded.limit() != 0).then(|| digest.to_string())
}

/// Creates `path` with `bytes` and flushes it to disk; removes it on failure.
fn write_new(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let result = File::options().write(true).create_new(true).open(path).and_then(|mut file| {
        file.write_all(bytes)?;
        file.sync_all()
    });
    if result.is_err() {
        let _ = fs::remove_file(path);
    }
    result
}

/// Requires the staged candidate to report exactly `xllock <version>`.
fn verify_staged_version(path: &Path, version: Version) -> Result<(), UpgradeError> {
    let asset = archive_name(version, release::TARGET.unwrap_or_default());
    let invalid = |detail: &str| {
        verification_failed(format!("the downloaded executable {detail}; the installation was not changed"), &asset)
    };
    let mut child = Command::new(path)
        .arg("--version")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| invalid("could not start"))?;
    let stdout = child.stdout.take().expect("stdout is piped");
    let reader = std::thread::spawn(move || {
        let mut output = Vec::new();
        let _ = stdout.take(256).read_to_end(&mut output);
        output
    });
    let deadline = Instant::now() + STAGED_VERSION_TIMEOUT;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(20)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(invalid("did not report its version in time"));
            }
        }
    };
    let output = reader.join().unwrap_or_default();
    if status.success() && String::from_utf8_lossy(&output).trim_end() == format!("xllock {version}") {
        Ok(())
    } else {
        Err(invalid(&format!("does not report xllock {version}")))
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU64, Ordering};

    use flate2::{Compression, write::GzEncoder};

    use super::*;

    const TARGET: &str = "win32-x64";
    static NEXT_DIRECTORY: AtomicU64 = AtomicU64::new(0);

    fn version(text: &str) -> Version {
        Version::parse(text).unwrap()
    }

    fn temporary_directory() -> PathBuf {
        let directory = std::env::temp_dir().join(format!(
            "xllock-upgrade-unit-{}-{}",
            std::process::id(),
            NEXT_DIRECTORY.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&directory);
        fs::create_dir_all(&directory).unwrap();
        fs::canonicalize(directory).unwrap()
    }

    fn archive(entries: &[(&str, &[u8], tar::EntryType)]) -> Vec<u8> {
        let mut builder = tar::Builder::new(GzEncoder::new(Vec::new(), Compression::fast()));
        for (name, bytes, kind) in entries {
            let mut header = tar::Header::new_ustar();
            header.set_entry_type(*kind);
            header.set_size(bytes.len() as u64);
            header.set_mode(0o755);
            if kind.is_symlink() {
                header.set_link_name("elsewhere").unwrap();
            }
            // The raw name, so a test can carry names the builder would
            // normalize or refuse.
            header.as_old_mut().name[..name.len()].copy_from_slice(name.as_bytes());
            header.set_cksum();
            builder.append(&header, *bytes).unwrap();
        }
        builder.into_inner().unwrap().finish().unwrap()
    }

    /// A fake installed executable with a matching receipt.
    fn installation(directory: &Path, running: &str) -> Installation {
        let executable = directory.join(EXECUTABLE);
        fs::write(&executable, b"old executable").unwrap();
        let receipt = Receipt::new(version(running), TARGET, executable.clone(), sha256_hex(b"old executable"));
        fs::write(directory.join(RECEIPT_FILE), receipt_json(&receipt)).unwrap();
        Installation::at(executable, version(running), TARGET).unwrap()
    }

    fn entries(directory: &Path) -> Vec<String> {
        let mut names = fs::read_dir(directory)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect::<Vec<_>>();
        names.sort();
        names
    }

    #[test]
    fn executable_digest_preserves_lowercase_hex_and_rejects_oversized_input() {
        let expected = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        assert_eq!(sha256_hex(b"abc"), expected);
        assert_eq!(bounded_sha256(&b"abc"[..], 3).as_deref(), Some(expected));
        assert_eq!(bounded_sha256(&b"abcd"[..], 3), None);
    }

    #[test]
    fn checksum_list_requires_one_exact_digest() {
        let digest = "a".repeat(64);
        let archive = "xllock-0.2.0-win32-x64.tar.gz";
        let list = format!("{digest}  {archive}\n{}  install.ps1\n", "b".repeat(64));
        assert_eq!(checksum_entry(list.as_bytes(), archive).unwrap(), digest);
        let crlf = format!("{}  {archive}\r\n", digest.to_uppercase());
        assert_eq!(checksum_entry(crlf.as_bytes(), archive).unwrap(), digest);
        for invalid in [
            String::new(),
            format!("{digest}  {archive}\n{digest}  {archive}\n"),
            format!("{}  {archive}\n", "z".repeat(64)),
            format!("{digest} {archive}\n"),
            format!("{digest}  {archive}.sig\n"),
        ] {
            assert!(checksum_entry(invalid.as_bytes(), archive).is_err(), "{invalid:?}");
        }
    }

    #[test]
    fn archive_holds_the_executable_and_license_and_only_plain_extra_files() {
        let file = tar::EntryType::Regular;
        let base: [(&str, &[u8], tar::EntryType); 2] =
            [(EXECUTABLE, b"binary", file), (LICENSE_ENTRY, b"license", file)];
        let with = |extra: &[(&str, &[u8], tar::EntryType)]| archive(&[&base[..], extra].concat());
        for valid in [
            archive(&base),
            with(&[("THIRD-PARTY-NOTICES.txt", b"notices", file)]),
            // Order does not matter.
            archive(&[(LICENSE_ENTRY, b"license", file), ("README.txt", b"x", file), (EXECUTABLE, b"binary", file)]),
        ] {
            assert_eq!(executable_from_archive(&valid).unwrap(), b"binary");
        }
        let many: Vec<String> = (0..MAX_ARCHIVE_ENTRIES - 1).map(|i| format!("extra-{i}.txt")).collect();
        let many: Vec<(&str, &[u8], tar::EntryType)> =
            many.iter().map(|n| (n.as_str(), b"x".as_slice(), file)).collect();
        for (case, invalid) in [
            ("no license", archive(&[(EXECUTABLE, b"binary", file)])),
            ("no executable", archive(&[(LICENSE_ENTRY, b"license", file)])),
            ("two executables", with(&[(EXECUTABLE, b"binary", file)])),
            ("two licenses", with(&[(LICENSE_ENTRY, b"license", file)])),
            ("another exe", with(&[("helper.exe", b"x", file)])),
            ("exe in another case", with(&[("XLLOCK.EXE", b"x", file)])),
            ("license in another case", with(&[("license.md", b"x", file)])),
            ("nested path", with(&[("notices/THIRD-PARTY-NOTICES.txt", b"x", file)])),
            ("backslash path", with(&[(r"notices\THIRD-PARTY-NOTICES.txt", b"x", file)])),
            ("parent", with(&[("..", b"", file)])),
            ("stream colon", with(&[("NOTICES.txt:hidden", b"x", file)])),
            ("trailing dot", with(&[("xllock.exe.", b"x", file)])),
            ("symlink extra", with(&[("THIRD-PARTY-NOTICES.txt", b"", tar::EntryType::Symlink)])),
            ("hard link extra", with(&[("THIRD-PARTY-NOTICES.txt", b"", tar::EntryType::Link)])),
            ("directory", with(&[("notices", b"", tar::EntryType::Directory)])),
            (
                "symlink executable",
                archive(&[(EXECUTABLE, b"", tar::EntryType::Symlink), (LICENSE_ENTRY, b"license", file)]),
            ),
            ("empty executable", archive(&[(EXECUTABLE, b"", file), (LICENSE_ENTRY, b"license", file)])),
            ("nested executable", archive(&[("bin/xllock.exe", b"binary", file), (LICENSE_ENTRY, b"license", file)])),
            ("too many entries", with(&many)),
            ("not gzip", b"not gzip".to_vec()),
        ] {
            assert!(executable_from_archive(&invalid).is_none(), "{case}");
        }
        // The entry bound leaves room for this many extra files.
        assert!(executable_from_archive(&with(&many[1..])).is_some());
    }

    #[test]
    fn manifest_must_name_one_valid_archive_for_the_target() {
        let manifest = |tag: &str, targets: Value| {
            serde_json::to_vec(&json!({"version": "0.2.0", "tag": tag, "sourceRevision": "0", "targets": targets}))
                .unwrap()
        };
        let entry = |target: &str, archive: &str| json!({"target": target, "archive": archive, "sha256": "c".repeat(64), "runtimeCertified": true});
        let good = entry(TARGET, "xllock-0.2.0-win32-x64.tar.gz");
        let release = parse_release(&manifest("v0.2.0", json!([good])), TARGET).unwrap();
        assert_eq!(release.version, version("0.2.0"));
        assert_eq!(release.entry.unwrap().sha256, "c".repeat(64));
        assert!(parse_release(&manifest("v0.2.0", json!([good])), "win32-arm64").unwrap().entry.is_none());
        for (tag, targets) in [
            ("v0.1.0", json!([good])),
            ("0.2.0", json!([good])),
            ("v0.2.0", json!([good, good])),
            ("v0.2.0", json!([entry(TARGET, "xllock-0.1.0-win32-x64.tar.gz")])),
        ] {
            assert!(parse_release(&manifest(tag, targets), TARGET).is_err(), "{tag}");
        }
        assert!(
            parse_release(b"{\"version\": \"0.2.0-rc.1\", \"tag\": \"v0.2.0-rc.1\", \"targets\": []}", TARGET).is_err()
        );
    }

    #[test]
    fn only_an_executable_matching_its_receipt_is_managed() {
        let directory = temporary_directory();
        let executable = directory.join(EXECUTABLE);
        let check = || Installation::at(executable.clone(), version("0.1.0"), TARGET);
        fs::write(&executable, b"old executable").unwrap();
        assert_eq!(check().unwrap_err().code, "unmanaged_installation");

        let installed = installation(&directory, "0.1.0");
        assert_eq!(installed.executable, executable);
        let old = sha256_hex(b"old executable");
        let mismatches = [
            Receipt::new(version("0.0.9"), TARGET, executable.clone(), old.clone()),
            Receipt::new(version("0.1.0"), "win32-arm64", executable.clone(), old.clone()),
            Receipt::new(version("0.1.0"), TARGET, directory.join("other.exe"), old),
            Receipt::new(version("0.1.0"), TARGET, executable.clone(), sha256_hex(b"tampered")),
        ];
        for receipt in &mismatches {
            fs::write(directory.join(RECEIPT_FILE), receipt_json(receipt)).unwrap();
            assert_eq!(check().unwrap_err().code, "upgrade_receipt_mismatch", "{receipt:?}");
        }
        fs::write(directory.join(RECEIPT_FILE), b"{\"schemaVersion\": 1}").unwrap();
        assert_eq!(check().unwrap_err().code, "upgrade_receipt_mismatch");
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn publication_replaces_the_executable_and_then_the_receipt() {
        let directory = temporary_directory();
        let installed = installation(&directory, "0.1.0");
        let staged = directory.join("staged");
        let staged_receipt = directory.join("staged-receipt");
        fs::write(&staged, b"new executable").unwrap();
        let receipt =
            Receipt::new(version("0.2.0"), TARGET, installed.executable.clone(), sha256_hex(b"new executable"));
        fs::write(&staged_receipt, receipt_json(&receipt)).unwrap();
        installed.publish(&staged, &staged_receipt).unwrap();
        assert_eq!(fs::read(&installed.executable).unwrap(), b"new executable");
        Installation::at(installed.executable.clone(), version("0.2.0"), TARGET).unwrap();
        assert_eq!(entries(&directory), [RECEIPT_FILE, EXECUTABLE]);
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn failed_publication_restores_the_previous_installation() {
        let directory = temporary_directory();
        let installed = installation(&directory, "0.1.0");
        let staged = directory.join("staged");
        fs::write(&staged, b"new executable").unwrap();
        // A missing staged receipt fails after the executable is in place.
        let error = installed.publish(&staged, &directory.join("missing-receipt")).unwrap_err();
        assert_eq!(error.code, "upgrade_failed", "{error:?}");
        assert_eq!(fs::read(&installed.executable).unwrap(), b"old executable");
        Installation::at(installed.executable.clone(), version("0.1.0"), TARGET).unwrap();
        assert_eq!(entries(&directory), [RECEIPT_FILE, EXECUTABLE]);
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn restoration_moves_the_previous_executable_back_over_the_new_one() {
        let directory = temporary_directory();
        let installed = installation(&directory, "0.1.0");
        let backup = directory.join("backup");
        fs::rename(&installed.executable, &backup).unwrap();
        fs::write(&installed.executable, b"new executable").unwrap();
        let error = installed.restore(&backup, "simulated failure");
        assert_eq!(error.code, "upgrade_failed", "{error:?}");
        assert!(error.message.ends_with("the previous installation was restored"), "{error:?}");
        Installation::at(installed.executable.clone(), version("0.1.0"), TARGET).unwrap();
        assert_eq!(entries(&directory), [RECEIPT_FILE, EXECUTABLE]);
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn unrecoverable_restoration_names_the_remaining_paths() {
        let directory = temporary_directory();
        let installed = installation(&directory, "0.1.0");
        // The new executable is in place: recovery must replace it.
        let error = installed.restore(&directory.join("missing-backup"), "simulated failure");
        assert_eq!(error.code, "upgrade_recovery_required");
        let hint = error.hint.unwrap();
        assert!(hint.contains("Move-Item -Force -LiteralPath") && hint.contains("missing-backup"), "{hint}");
        assert!(hint.contains("or reinstall"), "{hint}");
        assert!(error.details["backup"].as_str().unwrap().ends_with("missing-backup"));
        // Nothing is in place: recovery moves the backup back.
        fs::remove_file(&installed.executable).unwrap();
        let hint = installed.restore(&directory.join("missing-backup"), "simulated failure").hint.unwrap();
        assert!(hint.contains("Move-Item -LiteralPath") && !hint.contains("-Force"), "{hint}");
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn an_unreadable_executable_is_not_reported_as_a_digest_mismatch() {
        use std::os::windows::fs::OpenOptionsExt as _;
        let directory = temporary_directory();
        let installed = installation(&directory, "0.1.0");
        // Another process opening the file without sharing stops reads.
        let held = File::options().read(true).share_mode(0).open(&installed.executable).unwrap();
        let error = Installation::at(installed.executable.clone(), version("0.1.0"), TARGET).unwrap_err();
        assert_eq!(error.code, "upgrade_receipt_mismatch");
        assert!(error.message.contains("could not be read"), "{error:?}");
        drop(held);
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn outcome_reports_installed_version_and_next_step() {
        let outcome = |updated, installable| {
            Outcome {
                running: version("0.1.0"),
                latest: version("0.2.0"),
                target: TARGET,
                release_url: "https://github.com/cpaikr/xllock/releases/tag/v0.2.0".to_owned(),
                executable: PathBuf::from(r"C:\bin\xllock.exe"),
                installable,
                updated,
            }
            .json()
        };
        let checked = outcome(false, true);
        assert_eq!(checked["installedVersion"], "0.1.0");
        assert_eq!(checked["updateAvailable"], true);
        assert_eq!(checked["nextStep"], "run xllock upgrade to install xllock 0.2.0");
        let upgraded = outcome(true, true);
        assert_eq!(upgraded["installedVersion"], "0.2.0");
        assert_eq!(upgraded["nextStep"], Value::Null);
        let incomplete = outcome(false, false);
        assert_eq!(incomplete["distribution"], "incomplete_distribution");
        assert!(incomplete["nextStep"].as_str().unwrap().contains("until the release is complete"));
    }

    #[test]
    fn reported_paths_drop_the_verbatim_prefix() {
        assert_eq!(plain(Path::new(r"\\?\C:\bin\xllock.exe")), r"C:\bin\xllock.exe");
        assert_eq!(plain(Path::new(r"\\?\UNC\server\share\xllock.exe")), r"\\server\share\xllock.exe");
        assert_eq!(plain(Path::new(r"C:\bin\xllock.exe")), r"C:\bin\xllock.exe");
    }

    #[test]
    fn a_held_lock_refuses_a_second_upgrade() {
        let directory = temporary_directory();
        let first = lock_installation(&directory).unwrap();
        assert_eq!(lock_installation(&directory).unwrap_err().code, "upgrade_locked");
        drop(first);
        lock_installation(&directory).unwrap();
        fs::remove_dir_all(directory).unwrap();
    }
}
