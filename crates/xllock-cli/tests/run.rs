//! `xllock run` and `xllock status` as real processes against a temporary
//! folder. Series members are placeholder files; the child is
//! `xllock-test-child`, whose steps are listed in its source.

use std::fs::OpenOptions;
use std::os::windows::fs::OpenOptionsExt as _;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use serde_json::Value;

const XLLOCK: &str = env!("CARGO_BIN_EXE_xllock");
const CHILD: &str = env!("CARGO_BIN_EXE_xllock-test-child");
const EDIT: &str = "Update revenue forecasts";

/// A per-test series folder under the system temp folder, removed on drop.
struct Work(PathBuf);

impl Work {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("xllock-test-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    fn path(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }

    fn file(&self, name: &str, bytes: &str) -> PathBuf {
        let path = self.path(name);
        std::fs::write(&path, bytes).unwrap();
        path
    }

    /// Files in the series folder, `.xllock/` left out.
    fn files(&self) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(&self.0)
            .unwrap()
            .map(|e| e.unwrap())
            .filter(|e| e.file_type().unwrap().is_file())
            .map(|e| e.file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }

    fn read(&self, name: &str) -> String {
        std::fs::read_to_string(self.path(name)).unwrap()
    }

    fn ledger(&self, key: &str) -> Vec<Value> {
        std::fs::read_to_string(self.path(&format!(".xllock/{key}.jsonl")))
            .unwrap_or_default()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect()
    }

    fn arg(&self, name: &str) -> String {
        self.path(name).to_str().unwrap().to_owned()
    }
}

impl Drop for Work {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

struct Run {
    code: i32,
    json: Value,
    stderr: String,
}

impl Run {
    fn from(out: Output) -> Self {
        let stdout = String::from_utf8(out.stdout).unwrap();
        assert!(stdout.ends_with('\n') && stdout.matches('\n').count() == 1, "one line: {stdout:?}");
        let json: Value = serde_json::from_str(&stdout).unwrap();
        let code = out.status.code().unwrap();
        assert_eq!(json["ok"], code == 0, "{json}");
        assert_eq!(json["metadata"]["contract"], "1");
        Self { code, json, stderr: String::from_utf8_lossy(&out.stderr).into_owned() }
    }

    fn ok(&self) -> &Value {
        assert_eq!(self.code, 0, "{}\nstderr: {}", self.json, self.stderr);
        &self.json["result"]
    }

    /// The error, asserting its code and exit status 1.
    fn error(&self, code: &str) -> &Value {
        assert_eq!((self.code, self.json["error"]["code"].as_str()), (1, Some(code)), "{}", self.json);
        &self.json["error"]
    }
}

fn command(args: &[&str], steps: &[&str]) -> Command {
    let mut cmd = Command::new(XLLOCK);
    cmd.arg("run").args(args);
    if !args.contains(&"--message") {
        cmd.args(["--message", EDIT]);
    }
    cmd.arg("--").arg(CHILD).args(steps);
    cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    cmd
}

/// `xllock run ARGS -- xllock-test-child STEPS`.
fn run(args: &[&str], steps: &[&str]) -> Run {
    Run::from(command(args, steps).output().unwrap())
}

fn spawn(args: &[&str], steps: &[&str]) -> Child {
    command(args, steps).spawn().unwrap()
}

fn xllock(args: &[&str]) -> Run {
    Run::from(Command::new(XLLOCK).args(args).stdin(Stdio::null()).output().unwrap())
}

fn status(series: &str) -> Value {
    xllock(&["status", "--series", series]).ok().clone()
}

fn wait_for(what: &str, mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(20);
    while !done() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn stamp_now() -> String {
    jiff::ZonedDateTime::now().strftime("%y%m%d_%H%M").to_string()
}

fn sha256_of(json: &Value) -> &str {
    json.as_str().filter(|s| s.len() == 64).unwrap_or_else(|| panic!("not a SHA-256: {json}"))
}

#[test]
fn publishes_the_next_version_named_by_the_current_time() {
    let w = Work::new();
    let base = w.file("Lead_261201_0900.xlsx", "v1");
    let before = stamp_now();
    let r = run(&["--series", base.to_str().unwrap()], &["print=hello from the child", "copy-base=+a"]);
    let after = stamp_now();
    let result = r.ok();

    let output = result["output"]["file"].as_str().unwrap();
    let stamp = output.strip_prefix("Lead_").unwrap().strip_suffix(".xlsx").unwrap();
    assert!(before.as_str() <= stamp && stamp <= after.as_str(), "{before} <= {stamp} <= {after}");
    assert_eq!(result["output"]["published"], true);
    assert_eq!(result["base"]["file"], "Lead_261201_0900.xlsx");
    assert_eq!(result["child"]["exitCode"], 0);
    assert_eq!(w.files(), ["Lead_261201_0900.xlsx", output]);
    assert_eq!(w.read(output), "v1+a");
    assert_eq!(w.read("Lead_261201_0900.xlsx"), "v1");
    assert_eq!(r.json["warnings"], serde_json::json!([]));
    // The child's stdout went to stderr; stdout is the document alone.
    assert!(r.stderr.contains("hello from the child"), "{}", r.stderr);

    let ledger = w.ledger("lead.xlsx");
    assert_eq!(ledger.len(), 1);
    assert_eq!((ledger[0]["outcome"].as_str(), ledger[0]["output"].as_str()), (Some("published"), Some(output)));
    assert_eq!(ledger[0]["outputSha256"], result["output"]["sha256"]);
    assert_eq!(ledger[0]["baseSha256"].as_str(), Some(sha256_of(&result["base"]["sha256"])));
    for timing in ["waitedMs", "childMs", "overheadMs"] {
        assert!(ledger[0][timing].is_u64(), "{timing}: {}", ledger[0]);
    }
    // The empty run folder and the holder record are gone.
    assert_eq!(std::fs::read_dir(w.path(".xllock/staging")).unwrap().count(), 0);
    assert!(!w.path(".xllock/lead.xlsx.holder.json").exists());

    // A second run builds on the first one's output.
    let second = run(&["--series", base.to_str().unwrap(), "--expect-base", output], &["copy-base=+b"]);
    let second = second.ok();
    assert_eq!(second["base"]["file"], output);
    assert_eq!(w.read(second["output"]["file"].as_str().unwrap()), "v1+a+b");
    assert!(second["output"]["file"].as_str().unwrap() > output);
}

#[test]
fn a_base_not_earlier_than_now_gets_the_next_minute() {
    let w = Work::new();
    // Stamped in the future: now is not later, so the base's stamp plus one
    // minute names the output, rolling over the year.
    let base = w.file("Lead_991231_2358.xlsm", "v1");
    let r = run(&["--series", base.to_str().unwrap()], &["copy-base=+a"]);
    assert_eq!(r.ok()["output"]["file"], "Lead_991231_2359.xlsm");
    let r = run(&["--series", base.to_str().unwrap()], &["copy-base=+b"]);
    // No stamp exists after 99-12-31 23:59.
    assert_eq!(r.error("no_series")["details"]["reason"], "no_later_stamp");
    let w = Work::new();
    let base = w.file("Lead_991230_2359_review.xlsx", "v1");
    assert_eq!(
        run(&["--series", base.to_str().unwrap()], &["copy-base="]).ok()["output"]["file"],
        "Lead_991231_0000_review.xlsx"
    );
}

#[test]
fn names_with_spaces_parentheses_and_korean_text() {
    let w = Work::new();
    let name = "리드 (Q3) 검토 v2_261201_0900.xlsb";
    w.file(name, "v1");
    let env_file = w.arg("env.txt");
    let r = run(&["--series", &w.arg(name)], &[&format!("env={env_file}"), "copy-base=+가"]);
    let result = r.ok();
    let output = result["output"]["file"].as_str().unwrap();
    let stamp = output.strip_prefix("리드 (Q3) 검토 v2_").and_then(|rest| rest.strip_suffix(".xlsb"));
    assert_eq!(stamp.map(str::len), Some("YYMMDD_HHMM".len()), "{output}");
    assert_eq!(w.read(output), "v1+가");

    let env = std::fs::read_to_string(&env_file).unwrap();
    let lines: Vec<&str> = env.lines().collect();
    assert_eq!(lines[0], w.arg(name));
    let staged = Path::new(lines[1]);
    assert_eq!(staged.file_name().unwrap().to_str(), Some(output));
    assert!(staged.starts_with(w.path(".xllock").join("staging")), "{}", staged.display());
    assert_eq!(lines[2], w.0.to_str().unwrap());
    assert_eq!(result["series"]["name"], "리드 (Q3) 검토 v2");
    assert_eq!(result["series"]["extension"], "xlsb");
}

fn spawn_waiter(mut cmd: Command) -> Child {
    #[cfg(debug_assertions)]
    {
        use std::io::{BufRead as _, BufReader};

        let mut child = cmd.env("XLLOCK_FIXTURE_WAITING", "1").spawn().unwrap();
        let mut signal = String::new();
        BufReader::new(child.stderr.as_mut().unwrap()).read_line(&mut signal).unwrap();
        assert_eq!(signal.trim(), "waiting");
        child
    }
    #[cfg(not(debug_assertions))]
    cmd.spawn().unwrap()
}

#[test]
fn two_concurrent_runs_take_turns() {
    let w = Work::new();
    let base = w.file("Lead_261201_0900.xlsx", "v1");
    let args = ["--series", base.to_str().unwrap(), "--wait", "30"];
    let log = w.arg("turns.log");
    let a = spawn(
        &args,
        &[
            &format!("append={log}|start A"),
            &format!("wait-for={}", w.arg("release")),
            "sleep=600",
            "copy-base=+A",
            &format!("append={log}|end A"),
        ],
    );
    wait_for("first writer", || w.path("turns.log").exists());
    let b = spawn_waiter(command(
        &args,
        &[&format!("append={log}|start B"), "sleep=600", "copy-base=+B", &format!("append={log}|end B")],
    ));
    w.file("release", "");
    let (a, b) = (Run::from(a.wait_with_output().unwrap()), Run::from(b.wait_with_output().unwrap()));
    let turns = std::fs::read_to_string(&log).unwrap();
    assert_eq!(turns.lines().collect::<Vec<_>>(), ["start A", "end A", "start B", "end B"]);
    assert_eq!(b.ok()["base"]["file"], a.ok()["output"]["file"]);
    assert_eq!(w.read(b.ok()["output"]["file"].as_str().unwrap()), "v1+A+B");
    assert_eq!(w.files().len(), 5); // Base, two outputs, log and release signal.

    let ledger = w.ledger("lead.xlsx");
    assert!(ledger.iter().all(|e| e["childMs"].as_u64().unwrap() >= 600), "{ledger:?}");
    // Debug builds signal contention before A starts its timed sleep.
    #[cfg(debug_assertions)]
    assert!(ledger[1]["waitedMs"].as_u64().unwrap() >= 500, "{ledger:?}");
}

/// The one line of `ledger` with `outcome: refused`, checked for the fields
/// every refusal has.
fn refusal<'a>(ledger: &'a [Value], code: &str) -> &'a Value {
    let refused: Vec<&Value> = ledger.iter().filter(|e| e["outcome"] == "refused").collect();
    assert_eq!(refused.len(), 1, "{ledger:?}");
    let line = refused[0];
    assert_eq!(line["code"], code, "{line}");
    assert!(line["finishedAt"].is_string() && line["pid"].is_u64(), "{line}");
    assert!(line["waitedMs"].is_u64() && line["overheadMs"].is_u64(), "{line}");
    assert!(line.get("runId").is_none() && line.get("base").is_none(), "{line}");
    line
}

#[test]
fn a_held_lock_is_reported_with_its_holder_and_refused_after_wait() {
    let edit = "할인율 가정 및 민감도 수정";
    let w = Work::new();
    let base = w.file("Lead_261201_0900.xlsx", "v1");
    let series = base.to_str().unwrap();
    let (ready, release) = (w.arg("ready"), w.arg("release"));
    let holder = spawn(
        &["--series", series, "--holder", "session A", "--message", &format!("  {edit}  ")],
        &["save=in progress", &format!("touch={ready}"), &format!("wait-for={release}"), "copy-base=+a"],
    );
    wait_for("the child to start", || Path::new(&ready).exists());

    let s = status(series);
    assert_eq!(s["lock"]["held"], true);
    let h = &s["lock"]["holder"];
    assert_eq!((h["label"].as_str(), h["pid"].as_u64()), (Some("session A"), Some(u64::from(holder.id()))));
    assert_eq!(h["base"], "Lead_261201_0900.xlsx");
    assert_eq!(h["message"], edit);
    // The running run's staged file is not a leftover.
    assert_eq!(s["staged"], serde_json::json!([]));

    let started = Instant::now();
    let r = run(&["--series", series, "--wait", "1", "--holder", "session B"], &[&format!("touch={}", w.arg("ran"))]);
    let error = r.error("locked");
    assert!(started.elapsed() >= Duration::from_secs(1));
    assert!(error["details"]["waitedMs"].as_u64().unwrap() >= 1000, "{error}");
    assert_eq!(error["details"]["holder"]["label"], "session A");
    assert_eq!(error["details"]["holder"]["message"], edit);
    assert!(error["message"].as_str().unwrap().contains(edit));
    assert!(error["message"].as_str().unwrap().contains("session A"), "{error}");
    assert!(!w.path("ran").exists());
    // Recorded without the lock, naming who held it.
    let line = refusal(&w.ledger("lead.xlsx"), "locked").clone();
    assert_eq!((line["holder"].as_str(), line["heldBy"]["label"].as_str()), (Some("session B"), Some("session A")));
    assert_eq!(line["heldBy"]["pid"].as_u64(), Some(u64::from(holder.id())));
    assert_eq!(line["heldBy"]["message"], edit);
    assert_eq!(line["message"], EDIT);
    assert!(line["waitedMs"].as_u64().unwrap() >= 1000, "{line}");

    std::fs::write(&release, "").unwrap();
    let held = Run::from(holder.wait_with_output().unwrap());
    assert_eq!(held.ok()["message"], edit);
    let s = status(series);
    assert_eq!(s["lock"], serde_json::json!({"held": false}));
    // status lists runs only; the refusal stays in the ledger file.
    assert_eq!(s["ledger"].as_array().map(Vec::len), Some(1), "{s}");
    assert_eq!(s["ledger"][0]["outcome"], "published");
    assert_eq!(s["ledger"][0]["message"], edit);
    assert_eq!(w.ledger("lead.xlsx").len(), 2);
}

#[test]
fn concurrent_locked_refusals_are_each_one_whole_line() {
    let w = Work::new();
    let base = w.file("Lead_261201_0900.xlsx", "v1");
    let series = base.to_str().unwrap();
    let (ready, release) = (w.arg("ready"), w.arg("release"));
    let holder = spawn(&["--series", series], &[&format!("touch={ready}"), &format!("wait-for={release}")]);
    wait_for("the child to start", || Path::new(&ready).exists());
    let label = "x".repeat(3000);
    let refused: Vec<Child> =
        (0..8).map(|_| spawn(&["--series", series, "--wait", "0", "--holder", &label], &["exit=0"])).collect();
    for child in refused {
        Run::from(child.wait_with_output().unwrap()).error("locked");
    }
    std::fs::write(&release, "").unwrap();
    Run::from(holder.wait_with_output().unwrap()).ok();
    let text = std::fs::read_to_string(w.path(".xllock/lead.xlsx.jsonl")).unwrap();
    // `ledger` parses every line; a torn or interleaved one would fail.
    let ledger = w.ledger("lead.xlsx");
    assert_eq!((text.lines().count(), ledger.len()), (9, 9));
    assert_eq!(ledger.iter().filter(|e| e["code"] == "locked" && e["holder"].as_str() == Some(&label)).count(), 8);
}

fn can_open_exclusively(path: &Path) -> bool {
    OpenOptions::new().read(true).share_mode(0).open(path).is_ok()
}

#[test]
fn killing_the_holder_kills_the_child_and_frees_the_lock() {
    let w = Work::new();
    let base = w.file("Lead_261201_0900.xlsx", "v1");
    let series = base.to_str().unwrap();
    let (ready, marker) = (w.arg("ready"), w.file("marker", ""));
    let mut holder = spawn(
        &["--series", series],
        &[&format!("hold={}", marker.display()), "save=half-written", &format!("touch={ready}"), "sleep=60000"],
    );
    wait_for("the child to start", || Path::new(&ready).exists());
    assert!(!can_open_exclusively(&marker), "the child holds the marker");

    holder.kill().unwrap();
    holder.wait().unwrap();
    // The child dies with xllock and lets go of the marker.
    wait_for("the child to die", || can_open_exclusively(&marker));

    // The holder record of the killed run is left behind but means nothing.
    assert!(w.path(".xllock/lead.xlsx.holder.json").exists());
    let s = status(series);
    assert_eq!(s["lock"], serde_json::json!({"held": false}));
    assert_eq!(s["staged"].as_array().unwrap().len(), 1, "{s}");

    let r = run(&["--series", series, "--wait", "2"], &["copy-base=+b"]);
    assert_eq!(w.read(r.ok()["output"]["file"].as_str().unwrap()), "v1+b");
}

#[test]
fn a_descendant_left_running_is_killed_before_publishing() {
    let w = Work::new();
    let series = w.file("Lead_261201_0900.xlsx", "v1");
    let started = w.arg("grandchild started");
    // The grandchild holds the staged output open with no sharing, which
    // would make the move fail if it were still running.
    let r = run(
        &["--series", series.to_str().unwrap()],
        &["save=done", &format!("spawn=hold-output;touch={started};sleep=60000"), &format!("wait-for={started}")],
    );
    let output = r.ok()["output"]["file"].as_str().unwrap().to_owned();
    assert_eq!(w.read(&output), "done");
}

#[test]
fn a_helper_still_running_after_the_wait_blocks_publishing() {
    let w = Work::new();
    let series = w.file("Lead_261201_0900.xlsx", "v1");
    let (started, marker) = (w.arg("helper started"), w.file("marker", ""));
    // As if the helper had started before the child was put in its own
    // job: only xllock's job holds it, so nothing kills it before publish.
    let mut cmd = command(
        &["--series", series.to_str().unwrap()],
        &[
            "save=done",
            &format!("spawn=hold={};touch={started};sleep=60000", marker.display()),
            &format!("wait-for={started}"),
        ],
    );
    cmd.env("XLLOCK_TEST_SKIP_CHILD_JOB", "1");
    let began = Instant::now();
    let r = Run::from(cmd.output().unwrap());
    assert!(began.elapsed() >= Duration::from_secs(5), "waited for the helper first");
    let details = &r.error("publish_failed")["details"];
    assert_eq!(details["stillRunning"].as_array().map(Vec::len), Some(1), "{details}");
    assert!(r.json["error"]["message"].as_str().unwrap().contains("still running"));
    // Not hashed, not published, left in place.
    assert_eq!(std::fs::read_to_string(details["staged"].as_str().unwrap()).unwrap(), "done");
    assert_eq!(w.files(), ["Lead_261201_0900.xlsx", "helper started", "marker"]);
    assert_eq!(w.ledger("lead.xlsx")[0]["outputSha256"], Value::Null);
    // The helper died when xllock exited.
    wait_for("the helper to die", || can_open_exclusively(&marker));
}

#[test]
fn base_moved_lists_only_publications_after_the_expected_version_through_the_resolved_base() {
    let w = Work::new();
    let path = w.file("Lead_981201_0900.xlsx", "v1");
    let series = path.to_str().unwrap();
    let first = run(&["--series", series], &["copy-base=+a"]);
    let expected = first.ok()["output"]["file"].as_str().unwrap();
    let second = run(&["--series", series, "--holder", "A", "--message", "Update WACC"], &["copy-base=+b"]);
    let middle = second.ok()["output"]["file"].as_str().unwrap();
    // Neither failure nor no-output should take credit for the next publication.
    run(&["--series", series, "--message", "Failed edit"], &["exit=3"]).error("child_failed");
    run(&["--series", series, "--message", "Dry run"], &["exit=0"]).ok();
    let third = run(&["--series", series], &["copy-base=+c"]);
    let newest = third.ok()["output"]["file"].as_str().unwrap();

    let expected_path = w.arg(&expected.to_uppercase());
    let stale = run(&["--series", series, "--expect-base", &expected_path], &["exit=3"]);
    let publications = &stale.error("base_moved")["details"]["publications"];
    assert_eq!(
        publications,
        &serde_json::json!([
            {"base":expected, "output":middle, "holder":"A", "message":"Update WACC"},
            {"base":middle, "output":newest, "holder":null, "message":EDIT}
        ])
    );
    // An explicit base can stop before the newest publication.
    let limited = run(&["--series", series, "--expect-base", expected, "--base", middle], &[]);
    assert_eq!(limited.error("base_moved")["details"]["publications"], serde_json::json!([publications[0]]));
}

#[test]
fn base_moved_tolerates_legacy_and_unreadable_history() {
    let w = Work::new();
    let base = "Lead_261201_0900.xlsx";
    let path = w.file(base, "v1");
    let series = path.to_str().unwrap();
    run(&["--series", series], &["copy-base=+a"]).ok();
    let mut legacy = w.ledger("lead.xlsx").remove(0);
    legacy.as_object_mut().unwrap().remove("message");
    let ledger = w.file(".xllock/lead.xlsx.jsonl", &format!("{legacy}\n"));
    let stale = || run(&["--series", series, "--expect-base", base], &["exit=3"]);
    let r = stale();
    let publications = &r.error("base_moved")["details"]["publications"];
    assert_eq!(publications[0]["output"], legacy["output"]);
    assert_eq!(publications[0].get("message"), Some(&Value::Null));
    let _held = OpenOptions::new().read(true).share_mode(0).open(ledger).unwrap();
    assert_eq!(stale().error("base_moved")["details"]["publications"], serde_json::json!([]));
}

#[test]
fn a_base_other_than_the_expected_one_is_refused() {
    let w = Work::new();
    w.file("Lead_261201_0900.xlsx", "v1");
    w.file("Lead_261202_0900.xlsx", "v2");
    let ran = w.arg("ran");
    let r = run(
        &["--series", &w.arg("Lead_261201_0900.xlsx"), "--expect-base", "Lead_261201_0900.xlsx"],
        &[&format!("touch={ran}")],
    );
    let details = &r.error("base_moved")["details"];
    assert_eq!(
        (details["expected"].as_str(), details["base"].as_str()),
        (Some("Lead_261201_0900.xlsx"), Some("Lead_261202_0900.xlsx"))
    );
    assert!(!Path::new(&ran).exists());
    assert_eq!(details["publications"], serde_json::json!([]));
    refusal(&w.ledger("lead.xlsx"), "base_moved");
    // A path works as well as a file name, in any case.
    let r = run(
        &["--series", &w.arg("Lead_261201_0900.xlsx"), "--expect-base", &w.arg("LEAD_261202_0900.XLSX")],
        &["copy-base=+a"],
    );
    r.ok();
    // A ledger holding only a refusal has no runs to compare the newest
    // with, so it is not called unrecorded.
    assert_eq!(r.json["warnings"], serde_json::json!([]));
}

#[test]
fn a_member_open_elsewhere_is_refused_and_named() {
    let w = Work::new();
    let older = w.file("Lead_261201_0900.xlsx", "v1");
    w.file("Lead_261202_0900.xlsx", "v2");
    // Excel's owner file names who has it open; it is not a member.
    let mut owner = vec![b' '; 165];
    owner[0] = 9;
    owner[1..10].copy_from_slice(b"Test User");
    std::fs::write(w.path("~$Lead_261201_0900.xlsx"), owner).unwrap();

    let held = OpenOptions::new().read(true).write(true).share_mode(0).open(&older).unwrap();
    let ran = w.arg("ran");
    let r = run(&["--series", &w.arg("Lead_261202_0900.xlsx")], &[&format!("touch={ran}")]);
    let error = r.error("open_elsewhere");
    assert_eq!(error["details"]["open"], serde_json::json!([{"file": "Lead_261201_0900.xlsx", "owner": "Test User"}]));
    assert!(!Path::new(&ran).exists());
    assert_eq!(refusal(&w.ledger("lead.xlsx"), "open_elsewhere")["open"], 1);
    let s = status(&w.arg("Lead_261202_0900.xlsx"));
    assert_eq!(s["openElsewhere"], serde_json::json!([{"file": "Lead_261201_0900.xlsx", "owner": "Test User"}]));

    // Closed: the owner file left behind does not block a run.
    drop(held);
    run(&["--series", &w.arg("Lead_261202_0900.xlsx")], &["copy-base=+a"]).ok();
}

#[test]
fn a_newest_copy_of_an_older_version_is_ambiguous_until_a_base_is_chosen() {
    let w = Work::new();
    w.file("Lead_261201_0900.xlsx", "same");
    w.file("Lead_261201_1200.xlsx", "different");
    w.file("Lead_261202_0900.xlsx", "same");
    let series = w.arg("Lead_261201_0900.xlsx");
    let r = run(&["--series", &series], &["copy-base=+a"]);
    let details = &r.error("ambiguous_latest")["details"];
    assert_eq!(
        details,
        &serde_json::json!({"newest": "Lead_261202_0900.xlsx", "duplicates": ["Lead_261201_0900.xlsx"]})
    );
    assert_eq!(status(&series)["ambiguousLatest"], *details);
    refusal(&w.ledger("lead.xlsx"), "ambiguous_latest");

    // The caller asked which is current and chose the older one.
    let r = run(&["--series", &series, "--base", "Lead_261201_0900.xlsx"], &["copy-base=+a"]);
    let result = r.ok();
    assert_eq!(result["base"]["file"], "Lead_261201_0900.xlsx");
    let output = result["output"]["file"].as_str().unwrap();
    assert!(output > "Lead_261202_0900.xlsx", "newer than every member: {output}");
    assert_eq!(w.read(output), "same+a");

    // --base must name an existing member of the same series.
    for bad in ["Lead_261203_0900.xlsx", "Other_261201_0900.xlsx", "Lead_261201_0900.xlsm"] {
        let r = run(&["--series", &series, "--base", bad], &["copy-base=+a"]);
        assert_eq!((r.code, r.json["error"]["code"].as_str()), (2, Some("invalid_invocation")), "{bad}");
    }
}

#[test]
fn a_child_that_fails_after_saving_publishes_nothing_and_leaves_the_staged_file() {
    let w = Work::new();
    let series = w.file("Lead_261201_0900.xlsx", "v1");
    let series = series.to_str().unwrap();
    let r = run(&["--series", series], &["save=partial", "eprint=something broke", "exit=3"]);
    let details = &r.error("child_failed")["details"];
    assert_eq!((details["exitCode"].as_i64(), details["baseChanged"].as_bool()), (Some(3), Some(false)));
    let staged = details["staged"].as_str().unwrap();
    assert_eq!(std::fs::read_to_string(staged).unwrap(), "partial");
    assert!(r.stderr.contains("something broke"));
    assert_eq!(w.files(), ["Lead_261201_0900.xlsx"]);
    assert_eq!(w.ledger("lead.xlsx")[0]["outcome"], "child_failed");

    let s = status(series);
    assert_eq!(s["lock"]["held"], false);
    assert_eq!(s["staged"], serde_json::json!([staged]));
    assert_eq!(s["ledger"].as_array().unwrap().len(), 1);
}

#[test]
fn a_command_that_cannot_start_is_a_child_failure() {
    let w = Work::new();
    let series = w.file("Lead_261201_0900.xlsx", "v1");
    let out = Command::new(XLLOCK)
        .args(["run", "--series", series.to_str().unwrap(), "--message", EDIT, "--", "no-such-program-for-xllock"])
        .output()
        .unwrap();
    let r = Run::from(out);
    assert_eq!(r.error("child_failed")["details"]["exitCode"], Value::Null);
}

#[test]
fn a_changed_base_is_not_published() {
    let w = Work::new();
    let series = w.file("Lead_261201_0900.xlsx", "v1");
    let r = run(&["--series", series.to_str().unwrap()], &["copy-base=+a", "modify-base"]);
    let details = &r.error("base_modified")["details"];
    assert_ne!(details["sha256Before"], details["sha256After"]);
    assert_eq!(std::fs::read_to_string(details["staged"].as_str().unwrap()).unwrap(), "v1+a");
    assert_eq!(w.files(), ["Lead_261201_0900.xlsx"]);
    assert_eq!(w.ledger("lead.xlsx")[0]["outcome"], "base_modified");
}

#[test]
fn a_taken_output_name_is_never_overwritten() {
    let w = Work::new();
    let series = w.file("Lead_261201_0900.xlsx", "v1");
    let r = run(&["--series", series.to_str().unwrap()], &["save=mine", "take-output"]);
    let details = &r.error("publish_failed")["details"];
    let output = Path::new(details["output"].as_str().unwrap());
    assert_eq!(std::fs::read_to_string(output).unwrap(), "someone else");
    assert_eq!(std::fs::read_to_string(details["staged"].as_str().unwrap()).unwrap(), "mine");
    assert_eq!(w.ledger("lead.xlsx")[0]["outcome"], "publish_failed");
}

#[test]
fn a_child_that_saves_nothing_succeeds_and_publishes_nothing() {
    let w = Work::new();
    let series = w.file("Lead_261201_0900.xlsx", "v1");
    let r = run(&["--series", series.to_str().unwrap()], &["print=nothing to do"]);
    let result = r.ok();
    assert_eq!((result["output"]["published"].as_bool(), &result["output"]["sha256"]), (Some(false), &Value::Null));
    assert_eq!(w.files(), ["Lead_261201_0900.xlsx"]);
    assert_eq!(std::fs::read_dir(w.path(".xllock/staging")).unwrap().count(), 0);
    assert_eq!(w.ledger("lead.xlsx")[0]["outcome"], "no_output");
}

#[test]
fn a_newest_version_saved_outside_xllock_is_noted() {
    let w = Work::new();
    let series = w.file("Lead_261201_0900.xlsx", "v1");
    let series = series.to_str().unwrap();
    // No ledger yet: nothing to compare with.
    run(&["--series", series], &["copy-base=+a"]).ok();
    // The person saves a version of their own.
    w.file("Lead_991201_0900.xlsx", "v1+a+person");
    let r = run(&["--series", series], &["copy-base=+b"]);
    r.ok();
    assert_eq!(r.json["warnings"][0]["code"], "unrecorded_newest", "{}", r.json);
    assert_eq!(xllock(&["status", "--series", series]).json["warnings"], serde_json::json!([]));
}

#[test]
fn paths_that_name_no_series() {
    let w = Work::new();
    w.file("notes.xlsx", "");
    for (series, reason) in [(w.arg("notes.xlsx"), "not_stamped"), (w.arg("Lead_261201_0900.xlsx"), "no_members")] {
        let r = run(&["--series", &series], &["copy-base=+a"]);
        assert_eq!(r.error("no_series")["details"]["reason"], reason);
        let r = xllock(&["status", "--series", &series]);
        assert_eq!(r.error("no_series")["details"]["reason"], reason);
    }
}

#[test]
fn reserved_device_names_are_refused() {
    let w = Work::new();
    for name in ["NUL", "CON", "COM1"] {
        let series = w.arg(&format!("{name}_261201_0900.xlsx"));
        for args in
            [vec!["run", "--series", &series, "--message", EDIT, "--", CHILD], vec!["status", "--series", &series]]
        {
            let r = xllock(&args);
            assert_eq!((r.code, r.json["error"]["code"].as_str()), (2, Some("invalid_invocation")), "{name}");
            assert_eq!(r.json["error"]["details"]["name"], name);
        }
    }
    assert!(!w.path(".xllock").exists());
}

#[test]
fn a_directory_at_the_output_path_is_not_a_staged_workbook() {
    let w = Work::new();
    let series = w.file("Lead_261201_0900.xlsx", "v1");
    let series = series.to_str().unwrap();
    let r = run(&["--series", series], &["mkdir-output"]);
    assert_eq!(r.ok()["output"]["published"], false);
    assert_eq!(status(series)["staged"], serde_json::json!([]));
}

#[test]
fn a_childs_pretty_flag_is_not_xllocks() {
    // A usage error: the document stays on one line although the child's
    // arguments contain --pretty.
    let r = xllock(&["run", "--message", EDIT, "--", CHILD, "--pretty"]);
    assert_eq!((r.code, r.json["error"]["code"].as_str()), (2, Some("invalid_invocation")));
}

#[test]
fn missing_blank_or_multiline_message_is_rejected_before_locking() {
    let w = Work::new();
    let path = w.file("Lead_261201_0900.xlsx", "v1");
    let marker = format!("touch={}", w.arg("ran"));
    for message in [None, Some(""), Some("  \t\u{3000}"), Some("one\ntwo")] {
        let mut args = vec!["run", "--series", path.to_str().unwrap(), "--holder", "A"];
        if let Some(text) = message {
            args.extend(["--message", text]);
        }
        args.extend(["--", CHILD, &marker]);
        let r = xllock(&args);
        assert_eq!((r.code, r.json["error"]["code"].as_str()), (2, Some("invalid_invocation")), "{}", r.json);
        assert!(r.json["error"]["message"].as_str().unwrap().contains("--message"), "{}", r.json);
        assert!(!w.path(".xllock").exists());
        assert!(!w.path("ran").exists());
    }
}

#[test]
fn invocation_errors_and_help() {
    let bare = Command::new(XLLOCK).output().unwrap();
    assert_eq!(bare.status.code(), Some(0));
    assert!(String::from_utf8(bare.stdout).unwrap().contains("Usage: xllock"));
    let r = xllock(&["run", "--series", "Lead_261201_0900.xlsx", "--message", EDIT]);
    assert_eq!(
        (r.code, r.json["error"]["code"].as_str(), r.json["command"].as_str()),
        (2, Some("invalid_invocation"), Some("run"))
    );
}

#[test]
fn status_reports_a_newest_member_held_open_without_failing() {
    let w = Work::new();
    w.file("Lead_261201_0900.xlsx", "v1");
    let newest = w.file("Lead_261202_0900.xlsx", "v1");
    let held = OpenOptions::new().read(true).write(true).share_mode(0).open(&newest).unwrap();
    let s = status(&w.arg("Lead_261201_0900.xlsx"));
    assert_eq!(s["openElsewhere"], serde_json::json!([{"file": "Lead_261202_0900.xlsx", "owner": null}]));
    // Not hashable while held, so not compared.
    assert_eq!(s["ambiguousLatest"], Value::Null);
    drop(held);
    assert_eq!(
        status(&w.arg("Lead_261201_0900.xlsx"))["ambiguousLatest"]["duplicates"],
        serde_json::json!(["Lead_261201_0900.xlsx"])
    );
}

#[test]
fn status_lists_no_leftovers_while_the_lock_holder_is_unknown() {
    let w = Work::new();
    let series = w.file("Lead_261201_0900.xlsx", "v1");
    std::fs::create_dir_all(w.path(".xllock/staging/some-run")).unwrap();
    w.file(".xllock/staging/some-run/Lead_261201_0901.xlsx", "staged");
    assert_eq!(status(series.to_str().unwrap())["staged"].as_array().unwrap().len(), 1);

    // A run that holds the lock and has no readable holder record.
    let lock =
        OpenOptions::new().read(true).write(true).create(true).truncate(false).open(w.path(".xllock/lead.xlsx.lock"));
    let lock = lock.unwrap();
    lock.try_lock().unwrap();
    let r = xllock(&["status", "--series", series.to_str().unwrap()]);
    let s = r.ok();
    assert_eq!(s["lock"], serde_json::json!({"held": true, "holder": null}), "{s}");
    assert_eq!(s["staged"], serde_json::json!([]), "{s}");
    assert_eq!(r.json["warnings"][0]["code"], "staged_not_listed", "{}", r.json);
    drop(lock);
    assert_eq!(status(series.to_str().unwrap())["staged"].as_array().unwrap().len(), 1);
}

#[test]
fn intervening_versions_either_side_of_the_output_block_publication() {
    for other in ["Lead_991231_0000.xlsx", "Lead_261201_0901.xlsx"] {
        let w = Work::new();
        let series = w.file("Lead_261201_0900.xlsx", "v1");
        let theirs = w.arg(other);
        let r = run(&["--series", series.to_str().unwrap()], &[&format!("append={theirs}|person"), "copy-base=+a"]);
        let d = &r.error("publish_failed")["details"];
        assert_eq!(std::fs::read(d["staged"].as_str().unwrap()).unwrap(), b"v1+a");
        assert!(d["conflict"].is_string());
        assert_eq!(w.files().len(), 2);
    }
}

#[path = "manual/mod.rs"]
mod manual;

#[test]
fn a_wait_too_long_to_represent_means_no_deadline() {
    let w = Work::new();
    let series = w.file("Lead_261201_0900.xlsx", "v1");
    run(&["--series", series.to_str().unwrap(), "--wait", &u64::MAX.to_string()], &["copy-base=+a"]).ok();
}
