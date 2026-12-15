use super::*;

fn activity(path: &str) -> Value {
    xllock(&["activity", "--series", path]).ok().clone()
}

fn wait(path: &str, label: &str, timeout: &str) -> Child {
    Command::new(XLLOCK)
        .args(["wait", "--series", path, "--message", "검토 결과 반영", "--holder", label, "--timeout", timeout])
        .stdout(Stdio::piped())
        .spawn()
        .unwrap()
}

#[test]
fn live_waiters_replan_from_the_publication_and_never_edit_on_a_stale_plan() {
    let w = Work::new();
    let path = w.file(NAME, "start");
    let series = path.to_str().unwrap();
    let other = w.file("리드 (Q3)_261201_0900.xlsx", "other");
    let mut user = launch(series);
    let edit = event(&mut user);
    assert_eq!(edit["event"], "edit");
    let observer = wait(series, "Claude Code", "30");
    let writer =
        spawn(&["--series", series, "--wait", "30", "--holder", "Codex", "--expect-base", NAME], &["save=stale"]);
    wait_for("two live waiters", || activity(series)["waiters"].as_array().unwrap().len() == 2);
    let snapshot = activity(series);
    assert_eq!(snapshot["manualRequested"], true);
    assert_eq!(snapshot["lock"]["holder"]["manual"], true);
    assert_eq!(
        snapshot["lock"]["holder"]["output"],
        Path::new(edit["output"].as_str().unwrap()).file_name().unwrap().to_str().unwrap()
    );
    assert_eq!(snapshot["base"], NAME);
    assert_eq!(snapshot["stagingDir"], w.path(".xllock").join("staging").to_str().unwrap());
    assert_eq!(snapshot["waiters"], status(series)["waiters"]);
    assert_eq!(activity(other.to_str().unwrap())["waiters"], serde_json::json!([]));
    let waiters = snapshot["waiters"].as_array().unwrap();
    assert!(
        waiters
            .iter()
            .any(|v| v["label"] == "Claude Code" && v["message"] == "검토 결과 반영" && v["pid"] == observer.id())
    );
    assert!(waiters.iter().any(|v| v["label"] == "Codex" && v["message"] == EDIT));
    assert_ne!(waiters[0]["runId"], waiters[1]["runId"]);
    std::fs::write(edit["staged"].as_str().unwrap(), "human").unwrap();
    send(&mut user, "closed");
    let result = finish(user);
    let published = &result.ok()["output"]["file"];
    assert_eq!(finish(observer).ok()["base"], *published);
    finish(writer).error("base_moved");
    assert_eq!(w.read(published.as_str().unwrap()), "human");
    assert_eq!(activity(series)["waiters"], serde_json::json!([]));
    assert_eq!(activity(series)["lock"]["held"], false);
}

#[test]
fn timeout_and_killed_waiters_leave_no_queue_or_turn() {
    let w = Work::new();
    let path = w.file(NAME, "start");
    let series = path.to_str().unwrap();
    let mut user = launch(series);
    assert_eq!(event(&mut user)["event"], "edit");
    let mut killed = wait(series, "Claude", "60");
    wait_for("registration", || activity(series)["waiters"][0]["pid"] == killed.id());
    let record = std::fs::read_dir(w.path(".xllock/waiters")).unwrap().next().unwrap().unwrap().path();
    let bytes = std::fs::read(&record).unwrap();
    killed.kill().unwrap();
    killed.wait().unwrap();
    wait_for("Windows to close the handle", || !record.exists());
    // Simulate a file copied back into place outside the registering process.
    std::fs::write(&record, bytes).unwrap();
    assert_eq!(activity(series)["waiters"], serde_json::json!([]));
    let timeout = finish(wait(series, "Codex", "1"));
    assert_eq!(timeout.error("locked")["details"]["holder"]["label"], "Explorer");
    assert_eq!(activity(series)["waiters"], serde_json::json!([]));
    send(&mut user, "cancel");
    finish(user).ok();
    assert_eq!(finish(wait(series, "Claude", "0")).ok()["base"], NAME);
    assert!(w.ledger("리드 (q3).xlsb").is_empty());
    assert_eq!(w.files(), [NAME]);
}

#[test]
fn activity_does_not_open_the_workbook_and_wait_validates_before_registration() {
    let w = Work::new();
    let path = w.file(NAME, "start");
    let series = path.to_str().unwrap();
    let _held = OpenOptions::new().read(true).share_mode(0).open(series).unwrap();
    assert_eq!(activity(series)["base"], NAME);
    assert!(!w.path(".xllock").exists());
    assert_eq!(xllock(&["wait", "--series", series, "--message", "a\nb"]).code, 2);
    finish(wait(&w.arg("Absent_261201_0900.xlsx"), "Codex", "0")).error("no_series");
    assert!(!w.path(".xllock").exists());
    // wait is for xllock admission only. run independently checks handles.
    assert_eq!(finish(wait(series, "Claude", "0")).ok()["base"], NAME);
    run(&["--series", series], &[]).error("open_elsewhere");
}

#[test]
fn wait_respects_a_pending_explorer_request_even_after_the_current_writer_leaves() {
    let w = Work::new();
    let path = w.file(NAME, "start");
    let series = path.to_str().unwrap();
    let first = active(&w, series);
    let mut user = launch(series);
    assert_eq!(event(&mut user)["event"], "busy");
    let mut observer = wait(series, "Codex", "30");
    wait_for("waiting before the handoff", || activity(series)["waiters"][0]["pid"] == observer.id());
    w.file("release", "");
    let first = finish(first);
    assert_eq!(activity(series)["manualRequested"], true);
    finish(wait(series, "Claude", "0")).error("locked");
    assert!(observer.try_wait().unwrap().is_none());
    send(&mut user, "wait");
    assert_eq!(event(&mut user)["event"], "edit");
    send(&mut user, "cancel");
    finish(user).ok();
    assert_eq!(finish(observer).ok()["base"], first.ok()["output"]["file"]);
}
