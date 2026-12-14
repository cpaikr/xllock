//! `xllock upgrade` as a real process: a copy of this build plays an older
//! receipt-managed installation, and a local HTTP server plays the GitHub
//! release origin. No network beyond loopback is used.
//!
//! The release origin and running version are overridden through
//! `XLLOCK_FIXTURE_*` variables, which only debug builds read; under
//! `cargo test --release` these tests are not built.
#![cfg(debug_assertions)]

use std::collections::HashMap;
use std::fs::File;
use std::io::{Read as _, Write as _};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use flate2::{Compression, write::GzEncoder};
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};

const XLLOCK: &str = env!("CARGO_BIN_EXE_xllock");
const CURRENT: &str = env!("CARGO_PKG_VERSION");
const EXECUTABLE: &str = "xllock.exe";
const RECEIPT: &str = ".xllock-receipt.json";
const LOCK: &str = ".xllock-upgrade.lock";
const TARGET: &str = "win32-x64";
const OLDER: &str = "0.0.1";
const MANIFEST_PATH: &str = "/cpaikr/xllock/releases/latest/download/release-manifest.json";

static NEXT_DIRECTORY: AtomicU64 = AtomicU64::new(0);

type Routes = Arc<Mutex<HashMap<String, Vec<u8>>>>;

/// A local release origin and a copied xllock installation.
struct Fixture {
    origin: String,
    directory: PathBuf,
    routes: Routes,
    requests: Arc<Mutex<Vec<String>>>,
    stop: Arc<AtomicBool>,
    server: Option<thread::JoinHandle<()>>,
}

impl Fixture {
    fn new() -> Self {
        let directory = std::env::temp_dir().join(format!(
            "xllock-upgrade-{}-{}",
            std::process::id(),
            NEXT_DIRECTORY.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&directory);
        std::fs::create_dir_all(directory.join("bin")).unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        listener.set_nonblocking(true).unwrap();
        let routes = Routes::default();
        let requests = Arc::new(Mutex::new(Vec::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let server = {
            let (routes, requests, stop) = (routes.clone(), requests.clone(), stop.clone());
            thread::spawn(move || {
                while !stop.load(Ordering::Relaxed) {
                    match listener.accept() {
                        Ok((socket, _)) => {
                            let (routes, requests) = (routes.clone(), requests.clone());
                            thread::spawn(move || serve(socket, &routes, &requests));
                        }
                        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => thread::sleep(Duration::from_millis(2)),
                        Err(e) => panic!("fixture accept: {e}"),
                    }
                }
            })
        };
        Self { origin, directory, routes, requests, stop, server: Some(server) }
    }

    fn bin(&self) -> PathBuf {
        self.directory.join("bin")
    }

    fn executable(&self) -> PathBuf {
        self.bin().join(EXECUTABLE)
    }

    /// Copies this build into place, with a receipt naming `version` when given.
    fn install(&self, version: Option<&str>) {
        std::fs::copy(XLLOCK, self.executable()).unwrap();
        if let Some(version) = version {
            let receipt = json!({
                "schemaVersion": 1,
                "manager": "standalone",
                "version": version,
                "target": TARGET,
                "executable": self.executable(),
                "releaseRepository": "cpaikr/xllock",
                "releaseTag": format!("v{version}"),
                "assetName": format!("xllock-{version}-{TARGET}.tar.gz"),
                "sha256": digest(&std::fs::read(self.executable()).unwrap()),
            });
            std::fs::write(self.bin().join(RECEIPT), format!("{receipt}\n")).unwrap();
        }
    }

    /// Publishes `version` as the latest release; `listed` overrides the
    /// archive digest in both the manifest and `SHA256SUMS`.
    fn publish(&self, version: &str, archive: &[u8], listed: Option<&str>) {
        let name = format!("xllock-{version}-{TARGET}.tar.gz");
        let sha256 = listed.map_or_else(|| digest(archive), str::to_owned);
        let manifest = json!({
            "version": version, "tag": format!("v{version}"), "sourceRevision": "0", "compiler": "rustc@1.92.0",
            "targets": [{"target": TARGET, "archive": name, "sha256": sha256, "runtimeCertified": true}],
        });
        let download = format!("/cpaikr/xllock/releases/download/v{version}");
        let mut routes = self.routes.lock().unwrap();
        routes.insert(MANIFEST_PATH.to_owned(), manifest.to_string().into_bytes());
        routes.insert(
            format!("{download}/SHA256SUMS"),
            format!("{sha256}  {name}\n{}  install.ps1\n", "0".repeat(64)).into_bytes(),
        );
        routes.insert(format!("{download}/{name}"), archive.to_vec());
    }

    /// Publishes `version` without an archive for this target.
    fn publish_incomplete(&self, version: &str) {
        let manifest = json!({"version": version, "tag": format!("v{version}"), "sourceRevision": "0", "targets": []});
        self.routes.lock().unwrap().insert(MANIFEST_PATH.to_owned(), manifest.to_string().into_bytes());
    }

    fn upgrade(&self, args: &[&str], running: Option<&str>) -> Output {
        let mut command = Command::new(self.executable());
        command
            .arg("upgrade")
            .args(args)
            .env("XLLOCK_FIXTURE_RELEASE_ORIGIN", &self.origin)
            .env_remove("XLLOCK_FIXTURE_RUNNING_VERSION")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        if let Some(running) = running {
            command.env("XLLOCK_FIXTURE_RUNNING_VERSION", running);
        }
        command.output().unwrap()
    }

    fn archive_requests(&self) -> usize {
        self.requests.lock().unwrap().iter().filter(|path| path.ends_with(".tar.gz")).count()
    }

    fn receipt(&self) -> Value {
        serde_json::from_slice(&std::fs::read(self.bin().join(RECEIPT)).unwrap()).unwrap()
    }

    /// The installation's files, other than executables set aside while running.
    fn entries(&self) -> Vec<String> {
        let mut names = std::fs::read_dir(self.bin())
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .filter(|name| !name.starts_with(".xllock-old-"))
            .collect::<Vec<_>>();
        names.sort();
        names
    }

    /// The executable's and receipt's bytes, to show they did not change.
    fn snapshot(&self) -> (Vec<u8>, Vec<u8>) {
        (std::fs::read(self.executable()).unwrap(), std::fs::read(self.bin().join(RECEIPT)).unwrap())
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        self.server.take().unwrap().join().unwrap();
        let _ = std::fs::remove_dir_all(&self.directory);
    }
}

fn serve(mut socket: TcpStream, routes: &Routes, requests: &Mutex<Vec<String>>) {
    socket.set_nonblocking(false).unwrap();
    let mut request = Vec::new();
    let mut buffer = [0; 1024];
    while !request.windows(4).any(|window| window == b"\r\n\r\n") {
        match socket.read(&mut buffer) {
            Ok(0) | Err(_) => return,
            Ok(read) => request.extend_from_slice(&buffer[..read]),
        }
    }
    let path = String::from_utf8_lossy(&request).split_whitespace().nth(1).unwrap_or_default().to_owned();
    requests.lock().unwrap().push(path.clone());
    let body = routes.lock().unwrap().get(&path).cloned();
    let (status, body) = body.map_or(("404 Not Found", Vec::new()), |body| ("200 OK", body));
    let _ = write!(socket, "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
    let _ = socket.write_all(&body);
}

fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn release_archive(executable: &[u8]) -> Vec<u8> {
    release_archive_with(executable, &[])
}

/// A release archive with `extra` entries after the executable and license.
fn release_archive_with(executable: &[u8], extra: &[(&str, tar::EntryType)]) -> Vec<u8> {
    let file = tar::EntryType::Regular;
    let mut builder = tar::Builder::new(GzEncoder::new(Vec::new(), Compression::fast()));
    let required = [(EXECUTABLE, executable, file), ("LICENSE.md", b"license".as_slice(), file)];
    let extra = extra.iter().map(|&(name, kind)| (name, if kind == file { b"extra".as_slice() } else { b"" }, kind));
    for (name, bytes, kind) in required.into_iter().chain(extra) {
        let mut header = tar::Header::new_ustar();
        header.set_entry_type(kind);
        header.set_size(bytes.len() as u64);
        header.set_mode(0o755);
        if kind.is_symlink() {
            header.set_link_name(EXECUTABLE).unwrap();
        }
        header.as_old_mut().name[..name.len()].copy_from_slice(name.as_bytes());
        header.set_cksum();
        builder.append(&header, bytes).unwrap();
    }
    builder.into_inner().unwrap().finish().unwrap()
}

/// The one stdout document, with an empty stderr: upgrade writes nothing else.
fn envelope(output: &Output) -> Value {
    assert!(output.stderr.is_empty(), "{}", String::from_utf8_lossy(&output.stderr));
    let stdout = String::from_utf8(output.stdout.clone()).unwrap();
    assert!(stdout.ends_with('\n') && stdout.matches('\n').count() == 1, "one line: {stdout:?}");
    let value: Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(value["ok"], output.status.success(), "{value}");
    assert_eq!(value["command"], "upgrade");
    assert_eq!(value["metadata"]["contract"], "1");
    value
}

/// The failure's `error`, asserting its code and exit status 1.
fn failure(output: &Output, code: &str) -> Value {
    let value = envelope(output);
    assert_eq!((output.status.code(), value["error"]["code"].as_str()), (Some(1), Some(code)), "{value}");
    assert_eq!(value["result"], Value::Null);
    value["error"].clone()
}

fn this_build() -> Vec<u8> {
    std::fs::read(XLLOCK).unwrap()
}

#[test]
fn upgrade_replaces_a_managed_installation_and_its_receipt() {
    let fixture = Fixture::new();
    fixture.install(Some(OLDER));
    fixture.publish(CURRENT, &release_archive(&this_build()), None);

    let checked = fixture.upgrade(&["--check"], Some(OLDER));
    assert!(checked.status.success());
    let checked = envelope(&checked)["result"].clone();
    assert_eq!(checked["updateAvailable"], true);
    assert_eq!(checked["updated"], false);
    assert_eq!(checked["installedVersion"], OLDER);
    assert_eq!(checked["latestVersion"], CURRENT);
    assert_eq!(checked["distribution"], "complete");
    assert_eq!(checked["nextStep"], format!("run xllock upgrade to install xllock {CURRENT}"));
    assert_eq!(fixture.archive_requests(), 0, "--check downloads nothing");
    assert_eq!(fixture.entries(), [RECEIPT, EXECUTABLE], "--check takes no lock");

    let upgraded = fixture.upgrade(&[], Some(OLDER));
    assert!(upgraded.status.success());
    let upgraded = envelope(&upgraded)["result"].clone();
    assert_eq!(upgraded["runningVersion"], OLDER);
    assert_eq!(upgraded["installedVersion"], CURRENT);
    assert_eq!(upgraded["updated"], true);
    assert_eq!(upgraded["target"], TARGET);
    assert_eq!(upgraded["nextStep"], Value::Null);
    let receipt = fixture.receipt();
    assert_eq!(receipt["version"], CURRENT);
    assert_eq!(receipt["releaseTag"], format!("v{CURRENT}"));
    assert_eq!(receipt["assetName"], format!("xllock-{CURRENT}-{TARGET}.tar.gz"));
    assert_eq!(receipt["executable"], json!(fixture.executable()), "the receipt keeps the installer's path");
    assert_eq!(receipt["sha256"], digest(&this_build()));
    assert_eq!(std::fs::read(fixture.executable()).unwrap(), this_build());
    assert_eq!(fixture.entries(), [RECEIPT, LOCK, EXECUTABLE]);

    // The replaced installation is managed at the new version.
    let current = envelope(&fixture.upgrade(&["--check"], None))["result"].clone();
    assert_eq!(current["updateAvailable"], false);
    assert_eq!(current["installedVersion"], CURRENT);
    assert_eq!(current["nextStep"], Value::Null);
}

#[test]
fn a_check_against_the_current_release_reports_no_update() {
    let fixture = Fixture::new();
    fixture.install(Some(CURRENT));
    fixture.publish(CURRENT, &release_archive(&this_build()), None);
    let current = envelope(&fixture.upgrade(&["--check"], None))["result"].clone();
    assert_eq!(
        (current["updateAvailable"].as_bool(), current["runningVersion"].as_str()),
        (Some(false), Some(CURRENT))
    );
    // Nothing newer: a real upgrade downloads nothing and changes nothing.
    let before = fixture.snapshot();
    let upgraded = envelope(&fixture.upgrade(&[], None))["result"].clone();
    assert_eq!(upgraded["updated"], false);
    assert_eq!(fixture.snapshot(), before);
    assert_eq!(fixture.archive_requests(), 0);
}

#[test]
fn a_checksum_mismatch_leaves_the_installation_unchanged() {
    let fixture = Fixture::new();
    fixture.install(Some(OLDER));
    let before = fixture.snapshot();
    fixture.publish(CURRENT, &release_archive(&this_build()), Some(&digest(b"other")));

    let error = failure(&fixture.upgrade(&[], Some(OLDER)), "upgrade_verification_failed");
    assert_eq!(error["details"]["asset"], format!("xllock-{CURRENT}-{TARGET}.tar.gz"));
    assert_eq!(fixture.snapshot(), before);
    assert_eq!(fixture.entries(), [RECEIPT, LOCK, EXECUTABLE]);
}

#[test]
fn an_extra_plain_file_in_the_archive_is_ignored() {
    let fixture = Fixture::new();
    fixture.install(Some(OLDER));
    let notices = [("THIRD-PARTY-NOTICES.txt", tar::EntryType::Regular)];
    fixture.publish(CURRENT, &release_archive_with(&this_build(), &notices), None);

    let upgraded = envelope(&fixture.upgrade(&[], Some(OLDER)))["result"].clone();
    assert_eq!(upgraded["updated"], true);
    assert_eq!(std::fs::read(fixture.executable()).unwrap(), this_build());
    // The extra file is never extracted.
    assert_eq!(fixture.entries(), [RECEIPT, LOCK, EXECUTABLE]);
}

#[test]
fn an_archive_with_a_nested_path_link_or_second_executable_is_refused() {
    let cases: [(&str, tar::EntryType); 3] = [
        ("notices/THIRD-PARTY-NOTICES.txt", tar::EntryType::Regular),
        ("THIRD-PARTY-NOTICES.txt", tar::EntryType::Symlink),
        ("helper.exe", tar::EntryType::Regular),
    ];
    for extra in cases {
        let fixture = Fixture::new();
        fixture.install(Some(OLDER));
        let before = fixture.snapshot();
        fixture.publish(CURRENT, &release_archive_with(&this_build(), &[extra]), None);

        let error = failure(&fixture.upgrade(&[], Some(OLDER)), "upgrade_verification_failed");
        assert_eq!(error["details"]["asset"], format!("xllock-{CURRENT}-{TARGET}.tar.gz"), "{extra:?}");
        assert_eq!(fixture.snapshot(), before, "{extra:?}");
        assert_eq!(fixture.entries(), [RECEIPT, LOCK, EXECUTABLE], "{extra:?}");
    }
}

#[test]
fn an_oversized_response_is_an_invalid_release() {
    let fixture = Fixture::new();
    fixture.install(Some(OLDER));
    // Over the 64 KiB manifest bound: retrying would not help.
    fixture.routes.lock().unwrap().insert(MANIFEST_PATH.to_owned(), vec![b' '; (64 << 10) + 1]);
    let error = failure(&fixture.upgrade(&["--check"], Some(OLDER)), "upgrade_release_invalid");
    assert!(error["message"].as_str().unwrap().contains("exceeds"), "{error}");
    assert!(error["details"]["url"].as_str().unwrap().ends_with(MANIFEST_PATH), "{error}");
}

#[test]
fn a_candidate_reporting_another_version_is_not_installed() {
    let fixture = Fixture::new();
    fixture.install(Some(OLDER));
    let before = fixture.snapshot();
    fixture.publish("999.0.0", &release_archive(&this_build()), None);

    let error = failure(&fixture.upgrade(&[], Some(OLDER)), "upgrade_verification_failed");
    assert!(error["message"].as_str().unwrap().contains("does not report xllock 999.0.0"), "{error}");
    assert_eq!(fixture.snapshot(), before);
    assert_eq!(fixture.entries(), [RECEIPT, LOCK, EXECUTABLE]);
}

#[test]
fn installations_without_a_matching_receipt_are_not_managed() {
    let fixture = Fixture::new();
    fixture.install(None);
    fixture.publish(CURRENT, &release_archive(&this_build()), None);
    for args in [&["--check"][..], &[]] {
        let error = failure(&fixture.upgrade(args, Some(OLDER)), "unmanaged_installation");
        assert!(error["hint"].as_str().unwrap().contains("README"), "{error}");
        assert!(error["details"]["receipt"].as_str().unwrap().ends_with(RECEIPT), "{error}");
    }
    // An unmanaged installation is left exactly as it was, without a lock file.
    assert_eq!(fixture.entries(), [EXECUTABLE]);

    // A receipt for another version describes a different executable.
    fixture.install(Some("0.0.2"));
    failure(&fixture.upgrade(&["--check"], Some(OLDER)), "upgrade_receipt_mismatch");
    failure(&fixture.upgrade(&[], Some(OLDER)), "upgrade_receipt_mismatch");
    assert_eq!(fixture.entries(), [RECEIPT, EXECUTABLE]);
    assert!(fixture.requests.lock().unwrap().is_empty(), "refused before any request");
}

#[test]
fn a_concurrent_upgrade_is_refused() {
    let fixture = Fixture::new();
    fixture.install(Some(OLDER));
    let before = fixture.snapshot();
    fixture.publish(CURRENT, &release_archive(&this_build()), None);
    // Another upgrade holds the installation's lock.
    let held = File::options().create(true).truncate(false).write(true).open(fixture.bin().join(LOCK)).unwrap();
    held.try_lock().unwrap();

    let error = failure(&fixture.upgrade(&[], Some(OLDER)), "upgrade_locked");
    assert!(error["details"]["lock"].as_str().unwrap().ends_with(LOCK), "{error}");
    assert_eq!(fixture.snapshot(), before);
    assert!(fixture.requests.lock().unwrap().is_empty(), "refused before any request");
    // A check takes no lock, so it still answers.
    assert!(fixture.upgrade(&["--check"], Some(OLDER)).status.success());

    drop(held);
    assert!(fixture.upgrade(&[], Some(OLDER)).status.success());
}

#[test]
fn an_incomplete_release_is_reported_but_not_installed() {
    let fixture = Fixture::new();
    fixture.install(Some(OLDER));
    fixture.publish_incomplete(CURRENT);

    let checked = fixture.upgrade(&["--check"], Some(OLDER));
    assert!(checked.status.success());
    let checked = envelope(&checked)["result"].clone();
    assert_eq!(checked["updateAvailable"], true);
    assert_eq!(checked["distribution"], "incomplete_distribution");
    assert!(checked["nextStep"].as_str().unwrap().contains("until the release is complete"));

    failure(&fixture.upgrade(&[], Some(OLDER)), "upgrade_release_invalid");
    assert_eq!(fixture.archive_requests(), 0);
}

#[test]
fn no_published_release_is_reported_as_invalid() {
    let fixture = Fixture::new();
    fixture.install(Some(OLDER));
    let error = failure(&fixture.upgrade(&["--check"], Some(OLDER)), "upgrade_release_invalid");
    assert!(error["details"]["url"].as_str().unwrap().ends_with(MANIFEST_PATH), "{error}");
}

#[test]
fn an_unreachable_origin_is_reported_as_unavailable() {
    let fixture = Fixture::new();
    fixture.install(Some(OLDER));
    // Nothing listens on port 9 of the loopback address.
    let output = Command::new(fixture.executable())
        .args(["upgrade", "--check"])
        .env("XLLOCK_FIXTURE_RELEASE_ORIGIN", "http://127.0.0.1:9")
        .env("XLLOCK_FIXTURE_RUNNING_VERSION", OLDER)
        .stdin(Stdio::null())
        .output()
        .unwrap();
    failure(&output, "upgrade_source_unavailable");
}

#[test]
fn an_upgrade_removes_files_left_by_interrupted_upgrades() {
    let fixture = Fixture::new();
    fixture.install(Some(OLDER));
    for leftover in [".xllock-new-1.exe", ".xllock-old-1.exe", ".xllock-receipt-new-1.json"] {
        std::fs::write(fixture.bin().join(leftover), b"leftover").unwrap();
    }
    fixture.publish(CURRENT, &release_archive(&this_build()), None);
    assert!(fixture.upgrade(&[], Some(OLDER)).status.success());
    assert_eq!(fixture.entries(), [RECEIPT, LOCK, EXECUTABLE]);
    assert!(!fixture.bin().join(".xllock-old-1.exe").exists());
}

#[test]
fn a_prerelease_running_version_is_not_upgraded() {
    let fixture = Fixture::new();
    fixture.install(Some(OLDER));
    let error = failure(&fixture.upgrade(&["--check"], Some("0.2.0-rc.1")), "upgrade_unsupported");
    assert_eq!(error["details"]["runningVersion"], "0.2.0-rc.1");
    assert!(fixture.requests.lock().unwrap().is_empty());
}
