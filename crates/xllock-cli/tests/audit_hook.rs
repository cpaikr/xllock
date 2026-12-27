//! `xllock audit` and `xllock hook` as real processes against temporary
//! folders. Series members are placeholder files; ledgers are written by
//! real `xllock run`s with `xllock-test-child`. Every hook gets its own TMP
//! folder, so its cache never touches the real temp folder.

use std::fs::OpenOptions;
use std::os::windows::fs::OpenOptionsExt as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use serde_json::Value;

const XLLOCK: &str = env!("CARGO_BIN_EXE_xllock");
const CHILD: &str = env!("CARGO_BIN_EXE_xllock-test-child");

/// A per-test folder with `root/` (what is audited) and `tmp/` (the hook's
/// TMP), removed on drop.
struct Work(PathBuf);

impl Work {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("xllock-audit-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("root")).unwrap();
        std::fs::create_dir_all(dir.join("tmp")).unwrap();
        Self(dir)
    }

    fn root(&self) -> PathBuf {
        self.0.join("root")
    }

    /// Creates `root/<rel>` with `bytes`, and its folders.
    fn file(&self, rel: &str, bytes: &str) -> PathBuf {
        let path = self.root().join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, bytes).unwrap();
        path
    }

    /// A managed series in `root/<folder>`: one version, then one published
    /// by `xllock run`. Returns the published output's file name.
    fn managed(&self, folder: &str, name: &str) -> String {
        let first = self.file(&format!("{folder}/{name}_261201_0900.xlsx"), "v1");
        publish(&first)
    }

    fn cache_files(&self) -> Vec<PathBuf> {
        match std::fs::read_dir(self.0.join("tmp").join("xllock")) {
            Ok(entries) => entries.map(|e| e.unwrap().path()).collect(),
            Err(_) => Vec::new(),
        }
    }

    /// `xllock hook` in `root/`, with this test's TMP and `env`.
    fn hook(&self, env: &[(&str, &str)]) -> Hook {
        let tmp = self.0.join("tmp");
        let mut cmd = Command::new(XLLOCK);
        cmd.arg("hook").current_dir(self.root()).env("TMP", &tmp).env("TEMP", &tmp);
        cmd.env_remove("XLLOCK_HOOK_TTL_SECONDS");
        for (k, v) in env {
            cmd.env(k, v);
        }
        let out = cmd.stdin(Stdio::null()).output().unwrap();
        assert!(out.stdout.is_empty(), "hook prints nothing on stdout");
        Hook { code: out.status.code().unwrap(), stderr: String::from_utf8(out.stderr).unwrap() }
    }
}

impl Drop for Work {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[derive(Debug)]
struct Hook {
    code: i32,
    stderr: String,
}

impl Hook {
    fn clean(&self) {
        assert_eq!((self.code, self.stderr.as_str()), (0, ""), "{self:?}");
    }

    /// Asserts a report naming exactly `files` (paths ending so).
    fn reports(&self, files: &[&str]) {
        assert_eq!(self.code, 2, "{self:?}");
        assert!(self.stderr.starts_with("xllock: ") && self.stderr.ends_with("ignore this.\n"), "{self:?}");
        assert!(self.stderr.contains("redo the write with `xllock run`"), "{self:?}");
        for file in files {
            assert!(self.stderr.contains(file), "{file} in {self:?}");
        }
        assert_eq!(self.stderr.matches(".xlsx").count(), files.len(), "{self:?}");
    }
}

fn publish(series: &Path) -> String {
    let out = Command::new(XLLOCK)
        .args([
            "run",
            "--series",
            series.to_str().unwrap(),
            "--message",
            "Update forecast",
            "--",
            CHILD,
            "copy-base=+a",
        ])
        .stdin(Stdio::null())
        .output()
        .unwrap();
    let json: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(json["ok"], true, "{json}");
    json["result"]["output"]["file"].as_str().unwrap().to_owned()
}

fn audit(args: &[&str]) -> (i32, Value) {
    let out = Command::new(XLLOCK).arg("audit").args(args).stdin(Stdio::null()).output().unwrap();
    let stdout = String::from_utf8(out.stdout).unwrap();
    assert!(stdout.ends_with('\n') && stdout.matches('\n').count() == 1, "one line: {stdout:?}");
    (out.status.code().unwrap(), serde_json::from_str(&stdout).unwrap())
}

/// `(folder relative to root, name, lastPublished, unrecorded)` per series.
fn audited(w: &Work) -> Vec<(String, String, Value, Value)> {
    let (code, json) = audit(&["--root", w.root().to_str().unwrap()]);
    assert_eq!((code, &json["ok"]), (0, &Value::Bool(true)), "{json}");
    let root = w.root();
    json["result"]["series"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| {
            let folder = Path::new(s["folder"].as_str().unwrap()).strip_prefix(&root).unwrap();
            (
                folder.to_str().unwrap().replace('\\', "/"),
                s["name"].as_str().unwrap().to_owned(),
                s["lastPublished"].clone(),
                s["unrecorded"].clone(),
            )
        })
        .collect()
}

#[test]
fn audit_lists_managed_series_and_what_was_saved_outside_xllock() {
    let w = Work::new();
    let published = w.managed("deal", "Lead");
    // Saved outside xllock after the last published output.
    w.file("deal/Lead_991201_0900.xlsx", "person");
    // Another series in the same folder, never run through xllock.
    w.file("deal/Model_261201_0900.xlsx", "v1");
    w.file("deal/Model_991201_0900.xlsx", "v2");
    // A folder with series but no .xllock/ at all: not managed.
    w.file("loose/Lead_261201_0900.xlsx", "v1");
    w.file("loose/Lead_991201_0900.xlsx", "v2");
    // A ledger that never published: no unrecorded members.
    w.file("failed/Plan_261201_0900.xlsx", "v1");
    w.file("failed/Plan_991201_0900.xlsx", "v2");
    let out = Command::new(XLLOCK)
        .args(["run", "--series", w.root().join("failed/Plan_261201_0900.xlsx").to_str().unwrap()])
        .args(["--message", "Update forecast", "--", CHILD, "exit=3"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    // A .xllock/ folder without a ledger: not managed.
    std::fs::create_dir_all(w.root().join("locked-only/.xllock")).unwrap();
    w.file("locked-only/Lead_261201_0900.xlsx", "v1");

    assert_eq!(
        audited(&w),
        [
            (
                "deal".to_owned(),
                "Lead".to_owned(),
                Value::from(published),
                serde_json::json!(["Lead_991201_0900.xlsx"])
            ),
            ("failed".to_owned(), "Plan".to_owned(), Value::Null, serde_json::json!([])),
        ]
    );

    // An empty or missing root.
    let empty = Work::new();
    assert_eq!(audited(&empty), []);
    let (code, json) = audit(&["--root", empty.root().join("missing").to_str().unwrap()]);
    assert_eq!((code, json["error"]["code"].as_str()), (2, Some("invalid_invocation")), "{json}");
    assert!(json["error"]["details"]["root"].as_str().unwrap().ends_with("missing"));
}

#[test]
fn split_audit_and_hook_use_the_last_publication_for_each_suffix() {
    let w = Work::new();
    let first = w.file("Plan_261201_0900_A.xlsx", "a");
    let published_a = publish(&first);
    let second = w.file("Plan_991201_1300_B.xlsx", "b");
    let split =
        Command::new(XLLOCK).args(["series", "split", "--by", "suffix", "--series"]).arg(&first).output().unwrap();
    assert!(split.status.success(), "{split:?}");
    let published_b = publish(&second);
    w.hook(&[]).clean();

    // A stray in A predates B's publication. The most recent ledger
    // entry alone would miss it. C has never been published by xllock.
    let stray = "Plan_991201_1200_A.xlsx";
    w.file(stray, "a+manual");
    w.file("Plan_991201_1400_C.xlsx", "c");
    let groups = audited(&w);
    assert!(groups.iter().any(|(_, _, last, files)| last == &published_a && files == &serde_json::json!([stray])));
    assert!(groups.iter().any(|(_, _, last, files)| last == &published_b && files == &serde_json::json!([])));
    w.hook(&[]).reports(&[stray]);
    w.hook(&[]).clean();
}

#[test]
fn audit_reads_ledgers_written_before_timings_and_refusals() {
    let w = Work::new();
    w.file("deal/Lead_261201_0900.xlsx", "v1");
    w.file("deal/Lead_261201_0901.xlsx", "v1+a");
    w.file("deal/Lead_261201_0902.xlsx", "person");
    // A line as 0.1.1 wrote it, with no timing fields.
    w.file(
        "deal/.xllock/lead.xlsx.jsonl",
        concat!(
            r#"{"finishedAt":"2026-12-10T12:00:00Z","runId":"r","holder":null,"pid":1,"base":"Lead_261201_0900.xlsx","#,
            r#""baseSha256":"0000000000000000000000000000000000000000000000000000000000000000","output":"Lead_261201_0901.xlsx","#,
            r#""outcome":"published","outputSha256":null,"childExitCode":0}"#,
            "\n"
        ),
    );
    assert_eq!(
        audited(&w),
        [(
            "deal".to_owned(),
            "Lead".to_owned(),
            Value::from("Lead_261201_0901.xlsx"),
            serde_json::json!(["Lead_261201_0902.xlsx"])
        )]
    );
}

#[test]
fn the_walk_skips_tool_folders_and_stops_twelve_folders_deep() {
    let w = Work::new();
    w.managed("deal", "Lead");
    for skipped in [".git/x", ".tmp/x", ".other", "node_modules/x", "target", "AppData/Local/x", "TARGET/y"] {
        w.managed(skipped, "Lead");
    }
    let deep12 = (1..=12).map(|i| format!("d{i}")).collect::<Vec<_>>().join("/");
    let deep13 = format!("{deep12}/d13");
    w.managed(&deep12, "Lead");
    w.managed(&deep13, "Lead");

    let (code, json) = audit(&["--root", w.root().to_str().unwrap()]);
    assert_eq!(code, 0, "{json}");
    assert_eq!(json["warnings"][0]["code"], "walk_incomplete", "{json}");
    let folders: Vec<String> = audited(&w).into_iter().map(|s| s.0).collect();
    assert_eq!(folders, ["deal", deep12.as_str()]);

    assert!(json["warnings"][0]["message"].as_str().unwrap().contains("--max-depth unlimited"));
    for (depth, count, partial) in [("0", 0, true), ("1", 1, true), ("13", 3, false), ("unlimited", 3, false)] {
        let (code, result) = audit(&["--root", w.root().to_str().unwrap(), "--max-depth", depth]);
        assert_eq!(code, 0, "{result}");
        assert_eq!(result["result"]["series"].as_array().unwrap().len(), count);
        let warnings = result["warnings"].as_array().unwrap();
        assert_eq!(warnings.is_empty(), !partial);
        if partial {
            assert!(warnings[0]["message"].as_str().unwrap().contains(&format!("depth of {depth}.")));
        }
    }

    // The hook walks the same way: a stray in a skipped or too-deep folder
    // is never reported.
    w.hook(&[]).clean();
    for folder in [".git/x", "node_modules/x", "AppData/Local/x", deep13.as_str()] {
        w.file(&format!("{folder}/Lead_991201_0900.xlsx"), "stray");
    }
    w.hook(&[("XLLOCK_HOOK_TTL_SECONDS", "0")]).clean();
    w.file(&format!("{deep12}/Lead_991201_0900.xlsx"), "stray");
    w.hook(&[]).reports(&["d12\\Lead_991201_0900.xlsx"]);
}

#[test]
fn the_hook_baselines_then_reports_each_file_once() {
    let w = Work::new();
    w.managed("deal", "Lead");
    // Already there before the first hook: remembered, never reported.
    w.file("deal/Lead_991201_0800.xlsx", "old stray");
    w.hook(&[]).clean();
    assert_eq!(w.cache_files().len(), 1);
    let cache: Value = serde_json::from_slice(&std::fs::read(&w.cache_files()[0]).unwrap()).unwrap();
    assert_eq!(cache["version"], 1);
    assert_eq!(cache["folders"].as_array().unwrap().len(), 1, "{cache}");

    w.hook(&[]).clean();
    w.file("deal/Lead_991201_0900.xlsx", "person");
    w.hook(&[]).reports(&["deal\\Lead_991201_0900.xlsx"]);
    // Reported once, in every later session too.
    w.hook(&[]).clean();
    w.hook(&[("XLLOCK_HOOK_TTL_SECONDS", "0")]).clean();

    // Two at once, in two series folders.
    w.managed("other", "Model");
    w.hook(&[("XLLOCK_HOOK_TTL_SECONDS", "0")]).clean();
    w.file("deal/Lead_991201_1000.xlsx", "person again");
    w.file("other/Model_991201_1000.xlsx", "person");
    w.hook(&[]).reports(&["deal\\Lead_991201_1000.xlsx", "other\\Model_991201_1000.xlsx"]);

    // A version published through xllock is not reported.
    publish(&w.root().join("deal/Lead_261201_0900.xlsx"));
    w.hook(&[]).clean();
}

#[test]
fn a_newly_managed_series_is_found_at_the_next_walk() {
    let w = Work::new();
    w.managed("deal", "Lead");
    w.hook(&[]).clean();
    w.managed("new", "Plan");
    w.file("new/Plan_991201_0900.xlsx", "person");
    // The cached folder list does not have it yet.
    w.hook(&[]).clean();
    // The walk after the TTL does; the earlier walk was complete, so the
    // folder is new and its stray is reported.
    w.hook(&[("XLLOCK_HOOK_TTL_SECONDS", "0")]).reports(&["new\\Plan_991201_0900.xlsx"]);
}

#[test]
fn the_hook_fails_open_on_a_missing_or_corrupt_cache() {
    let w = Work::new();
    w.managed("deal", "Lead");
    w.hook(&[]).clean();
    let cache = w.cache_files().remove(0);

    // Missing: the next hook starts over and remembers silently.
    std::fs::remove_file(&cache).unwrap();
    w.file("deal/Lead_991201_0900.xlsx", "person");
    w.hook(&[]).clean();
    assert!(cache.exists());

    // Corrupt: the same.
    std::fs::write(&cache, "{not json").unwrap();
    w.file("deal/Lead_991201_1000.xlsx", "person");
    w.hook(&[]).clean();
    let rebuilt: Value = serde_json::from_slice(&std::fs::read(&cache).unwrap()).unwrap();
    assert_eq!(rebuilt["version"], 1);

    // And it works again afterwards.
    w.file("deal/Lead_991201_1100.xlsx", "person");
    w.hook(&[]).reports(&["deal\\Lead_991201_1100.xlsx"]);

    // A TMP the cache cannot be written to: silent, every time.
    let blocked = Work::new();
    blocked.managed("deal", "Lead");
    std::fs::write(blocked.0.join("tmp").join("xllock"), "a file where the folder goes").unwrap();
    blocked.hook(&[]).clean();
    blocked.file("deal/Lead_991201_0900.xlsx", "person");
    blocked.hook(&[]).clean();
}

#[test]
fn the_hook_passes_over_a_folder_it_cannot_read() {
    let w = Work::new();
    w.managed("a", "Lead");
    w.managed("b", "Model");
    w.hook(&[]).clean();

    // a's ledger is held open without sharing: a is passed over, b is not.
    let ledger = w.root().join("a/.xllock/lead.xlsx.jsonl");
    let held = OpenOptions::new().read(true).write(true).share_mode(0).open(&ledger).unwrap();
    w.file("a/Lead_991201_0900.xlsx", "person");
    w.file("b/Model_991201_0900.xlsx", "person");
    w.hook(&[]).reports(&["b\\Model_991201_0900.xlsx"]);
    // Nothing readable is new: silent.
    w.hook(&[]).clean();
    drop(held);
    w.hook(&[]).reports(&["a\\Lead_991201_0900.xlsx"]);

    // A series folder that cannot be listed at all.
    let b = w.root().join("b");
    let user = format!("{}\\{}", std::env::var("USERDOMAIN").unwrap(), std::env::var("USERNAME").unwrap());
    let denied = Command::new("icacls").arg(&b).args(["/deny", &format!("{user}:(RD)")]).output().unwrap();
    assert!(denied.status.success(), "{}", String::from_utf8_lossy(&denied.stdout));
    assert!(std::fs::read_dir(&b).is_err(), "the folder cannot be listed");
    let restore = || {
        Command::new("icacls").arg(&b).args(["/remove:d", &user]).output().unwrap();
    };
    w.file("b/Model_991201_1000.xlsx", "person");
    let unreadable = w.hook(&[("XLLOCK_HOOK_TTL_SECONDS", "0")]);
    restore();
    unreadable.clean();
    // Readable again: what it held while unreadable is reported now.
    w.hook(&[]).reports(&["b\\Model_991201_1000.xlsx"]);
}

#[test]
fn a_folder_unreadable_during_the_first_walk_is_baselined_when_found() {
    let w = Work::new();
    w.managed("deal", "Lead");
    w.file("deal/Lead_991201_0800.xlsx", "old stray");
    let deal = w.root().join("deal");
    let user = format!("{}\\{}", std::env::var("USERDOMAIN").unwrap(), std::env::var("USERNAME").unwrap());
    let denied = Command::new("icacls").arg(&deal).args(["/deny", &format!("{user}:(RD)")]).output().unwrap();
    assert!(denied.status.success());
    let first = w.hook(&[]);
    Command::new("icacls").arg(&deal).args(["/remove:d", &user]).output().unwrap();
    first.clean();
    // The first walk could not list it, so it was incomplete: the folder
    // found now may just have been out of reach, and its stray is old.
    w.hook(&[("XLLOCK_HOOK_TTL_SECONDS", "0")]).clean();
    w.file("deal/Lead_991201_0900.xlsx", "new stray");
    w.hook(&[]).reports(&["deal\\Lead_991201_0900.xlsx"]);
}

#[test]
fn every_spelling_of_the_root_shares_what_was_reported() {
    let w = Work::new();
    w.managed("deal", "Lead");
    w.hook(&[]).clean();
    w.file("deal/Lead_991201_0900.xlsx", "stray");
    w.hook(&[]).reports(&["Lead_991201_0900.xlsx"]);
    // Another session names the same folder in upper case.
    let upper = PathBuf::from(w.root().to_str().unwrap().to_uppercase());
    let tmp = w.0.join("tmp");
    let out = Command::new(XLLOCK)
        .arg("hook")
        .current_dir(&upper)
        .env("TMP", &tmp)
        .env("TEMP", &tmp)
        .env("XLLOCK_HOOK_TTL_SECONDS", "0")
        .output()
        .unwrap();
    assert_eq!((out.status.code(), out.stderr.as_slice()), (Some(0), &b""[..]));
    let cache: Value = serde_json::from_slice(&std::fs::read(&w.cache_files()[0]).unwrap()).unwrap();
    assert_eq!(cache["folders"].as_array().unwrap().len(), 1, "{cache}");
}

#[test]
fn the_hook_never_reads_stdin() {
    let w = Work::new();
    w.managed("deal", "Lead");
    let tmp = w.0.join("tmp");
    // stdin is a pipe that is never written to or closed: a hook that read
    // it would never finish.
    let mut child = Command::new(XLLOCK)
        .arg("hook")
        .current_dir(w.root())
        .env("TMP", &tmp)
        .env("TEMP", &tmp)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(20);
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status;
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            panic!("xllock hook waited on stdin");
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    assert_eq!(status.code(), Some(0));
    drop(child.stdin.take());
}

#[test]
fn the_hook_reports_unknown_arguments_without_failing() {
    let w = Work::new();
    let tmp = w.0.join("tmp");
    let out = Command::new(XLLOCK)
        .args(["hook", "--no-such-flag"])
        .current_dir(w.root())
        .env("TMP", &tmp)
        .env("TEMP", &tmp)
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(0));
    assert!(out.stdout.is_empty());
    assert!(String::from_utf8(out.stderr).unwrap().starts_with("xllock hook: "));
}

#[test]
fn joining_independent_histories_uses_the_highest_published_stamp() {
    let w = Work::new();
    let first = w.file("Plan_991201_1300_A.xlsx", "a");
    let second = w.file("Plan_261201_0900_B.xlsx", "b");
    let decide = |args: &[&str]| {
        let out = Command::new(XLLOCK).arg("series").args(args).arg("--series").arg(&first).output().unwrap();
        assert!(out.status.success(), "{out:?}");
    };
    decide(&["split", "--by", "suffix"]);
    let newest = publish(&first);
    publish(&second);
    w.hook(&[]).clean();
    decide(&["join"]);
    w.hook(&[]).clean();
    w.file("Plan_991201_1100_B.xlsx", "older");
    w.hook(&[]).clean();
    assert_eq!(audited(&w)[0].2, newest);
    let stray = "Plan_991201_1400_B.xlsx";
    w.file(stray, "external");
    w.hook(&[]).reports(&[stray]);
}
