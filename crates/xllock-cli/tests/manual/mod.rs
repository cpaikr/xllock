use super::*;
use std::io::{BufRead as _, BufReader, Write as _};

const NAME: &str = "리드 (Q3)_261201_0900.xlsb";

#[test]
fn empty_or_unchanged_output_never_becomes_latest() {
    let w = Work::new();
    let path = w.file(NAME, "start");
    let series = path.to_str().unwrap();
    let empty = run(&["--series", series], &["save="]);
    assert!(empty.error("publish_failed")["details"]["staged"].is_string());
    let unchanged = run(&["--series", series], &["copy-base="]);
    assert_eq!(unchanged.ok()["output"]["published"], false);
    assert!(unchanged.json["warnings"].as_array().unwrap().iter().any(|warning| warning["code"] == "unchanged_output"));
    assert_eq!(w.files(), [NAME]);
}

fn launch(series: &str) -> Child {
    Command::new(XLLOCK)
        .args(["manual", "--series", series])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap()
}

fn event(child: &mut Child) -> Value {
    let mut text = String::new();
    BufReader::new(child.stderr.as_mut().unwrap()).read_line(&mut text).unwrap();
    assert!(!text.is_empty(), "launcher event missing");
    serde_json::from_str(&text).unwrap()
}

fn send(child: &mut Child, cmd: &str) {
    writeln!(child.stdin.as_mut().unwrap(), "{cmd}").unwrap();
}

fn finish(child: Child) -> Run {
    Run::from(child.wait_with_output().unwrap())
}

fn active(w: &Work, series: &str) -> Child {
    let child = spawn(
        &["--series", series],
        &["copy-base=+AI", &format!("touch={}", w.arg("ready")), &format!("wait-for={}", w.arg("release"))],
    );
    wait_for("writer A", || w.path("ready").exists());
    child
}

#[test]
fn handle_opened_after_staging_blocks_publication_even_before_a_save() {
    let w = Work::new();
    let series = w.file(NAME, "start");
    let path = series.to_str().unwrap();
    let a = active(&w, path);
    let mut user = OpenOptions::new().read(true).write(true).share_mode(1).open(path).unwrap();
    let snapshot = status(path);
    assert_eq!(snapshot["lock"]["held"], true);
    assert_eq!(snapshot["openElsewhere"][0]["file"], NAME);
    w.file("release", "");
    let r = finish(a);
    let d = &r.error("publish_failed")["details"];
    assert!(d["conflict"].as_str().unwrap().contains(NAME));
    std::io::Seek::seek(&mut user, std::io::SeekFrom::End(0)).unwrap();
    user.write_all(b"+User").unwrap();
    drop(user);
    assert_eq!(w.read(NAME), "start+User");
    assert_eq!(std::fs::read(d["staged"].as_str().unwrap()).unwrap(), b"start+AI");
    assert_eq!(status(path)["base"], NAME);
    assert_eq!(w.ledger("리드 (q3).xlsb")[0]["outcome"], "publish_failed");
}

#[test]
fn a_same_name_save_invalidates_the_plan() {
    let w = Work::new();
    let path = w.file(NAME, "start");
    let series = path.to_str().unwrap();
    let before = status(series);
    w.file(NAME, "saved");
    let plan = |s: &Value| {
        run(
            &["--series", series, "--expect-base", NAME, "--expect-base-sha256", s["baseSha256"].as_str().unwrap()],
            &["copy-base=+AI"],
        )
    };
    assert_eq!(plan(&before).error("base_moved")["details"]["bytesChanged"], true);
    let after = plan(&status(series));
    assert_eq!(w.read(after.ok()["output"]["file"].as_str().unwrap()), "saved+AI");
    assert_eq!(run(&["--series", series, "--expect-base-sha256", "bad"], &[]).code, 2);
}

#[cfg(debug_assertions)]
#[test]
fn person_precedes_two_waiting_writers_then_both_replan() {
    let w = Work::new();
    let series = w.file(NAME, "start");
    let path = series.to_str().unwrap();
    let snapshot = status(path);
    let a = active(&w, path);
    let queue = |label: &str| {
        let mut child = command(
            &[
                "--series",
                path,
                "--wait",
                "30",
                "--holder",
                label,
                "--expect-base",
                NAME,
                "--expect-base-sha256",
                snapshot["baseSha256"].as_str().unwrap(),
            ],
            &["exit=9"],
        )
        .env("XLLOCK_FIXTURE_WAITING", "1")
        .spawn()
        .unwrap();
        let mut signal = String::new();
        BufReader::new(child.stderr.as_mut().unwrap()).read_line(&mut signal).unwrap();
        assert_eq!(signal.trim(), "waiting");
        child
    };
    let (mut b, mut c) = (queue("B"), queue("C"));
    let mut human = launch(path);
    let busy = event(&mut human);
    assert_eq!(busy["holder"]["message"], EDIT);
    assert!(busy["holder"]["startedAt"].is_string());
    assert_eq!(status(path)["manualRequested"], true);
    finish(launch(path)).error("locked");
    send(&mut human, "wait");
    w.file("release", "");
    let published = finish(a);
    let turn = event(&mut human);
    assert_eq!(turn["base"], published.ok()["output"]["path"]);
    assert_eq!(std::fs::read(turn["base"].as_str().unwrap()).unwrap(), b"start+AI");
    // Before Excel opens, while handles change, and after a save.
    let staged = turn["staged"].as_str().unwrap();
    for bytes in [None, Some("start+AI"), Some("start+AI+User")] {
        if let Some(bytes) = bytes {
            std::fs::write(staged, bytes).unwrap();
        }
        run(&["--series", path, "--wait", "0"], &["exit=9"]).error("locked");
        assert!(b.try_wait().unwrap().is_none() && c.try_wait().unwrap().is_none());
    }
    let other = w.file("Other_261201_0900.xlsb", "other");
    run(&["--series", other.to_str().unwrap(), "--wait", "0"], &["copy-base=+other"]).ok();
    send(&mut human, "closed");
    let user = finish(human);
    let latest = &user.ok()["output"]["file"];
    for child in [b, c] {
        assert_eq!(&finish(child).error("base_moved")["details"]["base"], latest);
    }
    for tag in ["+B", "+C"] {
        let fresh = status(path);
        run(
            &[
                "--series",
                path,
                "--expect-base",
                fresh["base"].as_str().unwrap(),
                "--expect-base-sha256",
                fresh["baseSha256"].as_str().unwrap(),
            ],
            &[&format!("copy-base={tag}")],
        )
        .ok();
    }
    assert_eq!(w.read(status(path)["base"].as_str().unwrap()), "start+AI+User+B+C");
}

#[test]
fn queued_cancel_read_only_and_disconnect_release_priority() {
    let w = Work::new();
    let path = w.file(NAME, "start");
    let series = path.to_str().unwrap();
    let a = active(&w, series);
    for choice in ["cancel", "read", "disconnect"] {
        let mut human = launch(series);
        assert_eq!(event(&mut human)["event"], "busy");
        send(&mut human, if choice == "disconnect" { "wait" } else { choice });
        let r = finish(human);
        if choice == "read" {
            assert_eq!(r.ok()["path"], series);
        } else {
            assert_eq!(r.ok()["state"], "cancelled");
        }
        assert_eq!(status(series)["manualRequested"], false);
    }
    w.file("release", "");
    finish(a).ok();
}

#[test]
fn idle_stale_selection_launch_failure_and_crash() {
    let w = Work::new();
    w.file(NAME, "start");
    let latest = w.file("리드 (Q3)_261201_0910.xlsb", "newest");
    let series = &w.arg(NAME);
    for kill in [false, true] {
        let mut human = launch(series);
        let turn = event(&mut human);
        assert_eq!(turn["base"], latest.to_str().unwrap());
        if kill {
            std::fs::write(turn["staged"].as_str().unwrap(), "saved").unwrap();
            human.kill().unwrap();
            human.wait().unwrap();
            assert_eq!(status(series)["staged"][0], turn["staged"]);
        } else {
            send(&mut human, "cancel");
            finish(human).ok();
        }
        run(&["--series", series, "--wait", "0"], &[]).ok();
    }
    assert_eq!(w.files().len(), 2);
    w.file("리드 (Q3)_261201_0920.xlsb", "newest");
    finish(launch(series)).error("ambiguous_latest");
    finish(launch(&w.arg("plain.xlsx"))).error("no_series");
}

#[test]
fn save_as_preserves_both_files_and_waits_for_actual_close() {
    let w = Work::new();
    let path = w.file(NAME, "start");
    let series = path.to_str().unwrap();
    let mut human = launch(series);
    let turn = event(&mut human);
    let staged = turn["staged"].as_str().unwrap();
    std::fs::write(staged, "intermediate").unwrap();
    w.file("리드 (Q3)_991201_0900.xlsb", "saved as");
    run(&["--series", series, "--wait", "0"], &[]).error("locked");
    send(&mut human, "closed");
    assert_eq!(finish(human).error("publish_failed")["details"]["staged"], staged);
    let resumed = run(&["--series", series, "--wait", "0"], &["copy-base=+AI"]);
    assert_eq!(w.read(resumed.ok()["output"]["file"].as_str().unwrap()), "saved as+AI");
    assert_eq!(std::fs::read(staged).unwrap(), b"intermediate");
}
