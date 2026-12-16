//! Explorer, agent and reporting commands must agree on the group even
//! when the selected name would sort last in an unresolved family.

use super::*;
use serde_json::json;

const FIRST: &str = "Plan_261201_0900_상향.xlsx";
const SECOND: &str = "Plan_261201_0900_하향.xlsx";

fn show(path: &str) -> Value {
    xllock(&["series", "show", "--series", path]).ok().clone()
}

fn split(path: &str) -> Run {
    xllock(&["series", "split", "--by", "suffix", "--series", path])
}

#[test]
fn no_command_can_choose_a_base_until_the_suffixes_are_resolved() {
    let w = Work::new();
    w.file(FIRST, "a");
    w.file(SECOND, "b");
    let path = &w.arg(FIRST);
    let group = show(path);
    assert_eq!(group["mode"], "auto");
    assert_eq!(group["ambiguous"], true);
    assert_eq!(group["members"], json!([FIRST, SECOND]));
    assert!(!w.path(".xllock").exists());
    for selected in [path, &w.arg(SECOND)] {
        for command in ["status", "activity", "manual"] {
            let reply = xllock(&[command, "--series", selected]);
            assert_eq!(reply.error("series_ambiguous")["details"]["members"], group["members"]);
            assert!(reply.stderr.is_empty(), "unexpected launcher event: {}", reply.stderr);
        }
        xllock(&["manual", "--require-series-rules", "--series", selected]).error("series_ambiguous");
        xllock(&["wait", "--series", selected, "--message", EDIT, "--timeout", "0"]).error("series_ambiguous");
        let marker = format!("touch={}", w.arg("ran"));
        run(&["--series", selected], &[&marker]).error("series_ambiguous");
        run(&["--series", selected, "--base", FIRST], &[&marker]).error("series_ambiguous");
    }
    assert_eq!(w.files(), [FIRST, SECOND]);
}

#[test]
fn a_new_suffix_during_an_edit_blocks_publication_and_keeps_the_staged_copy() {
    let w = Work::new();
    w.file(FIRST, "a");
    let path = &w.arg(FIRST);
    let writer = active(&w, path);
    w.file(SECOND, "b");
    w.file("release", "");
    let result = finish(writer);
    let staged = result.error("publish_failed")["details"]["staged"].as_str().unwrap();
    assert_eq!(std::fs::read(staged).unwrap(), b"a+AI");
    xllock(&["status", "--series", path]).error("series_ambiguous");
    split(path).ok();
    assert_eq!(status(path)["base"], FIRST);
    assert_eq!(status(path)["staged"], json!([staged]));
}

#[test]
fn unreadable_rules_never_fall_back_to_an_automatic_base() {
    let w = Work::new();
    w.file(FIRST, "a");
    let path = &w.arg(FIRST);
    std::fs::create_dir(w.path(".xllock")).unwrap();
    w.file(".xllock/plan.xlsx.series.json", "{");
    xllock(&["status", "--series", path]).error("io_error");
    run(&["--series", path], &["exit=9"]).error("io_error");
    assert_eq!(w.read(".xllock/plan.xlsx.series.json"), "{");
}

#[test]
fn join_confirms_only_the_reviewed_suffixes_and_rejects_stale_decisions() {
    let w = Work::new();
    let plain = "Plan_261201_0850.xlsx";
    w.file(plain, "draft");
    let path = &w.arg(plain);
    // A missing selection must not silently pick another suffix.
    xllock(&["status", "--series", &w.arg(FIRST)]).error("series_ambiguous");
    w.file(FIRST, "review");
    let before = show(path);
    assert_eq!(before["ambiguous"], true);
    let revision = before["revision"].as_str().unwrap();
    let join = |rev: &str| xllock(&["series", "join", "--series", path, "--expect-revision", rev]);
    assert_eq!(join(revision).ok()["mode"], "join");
    assert_eq!(status(path)["base"], FIRST);
    xllock(&["series", "split", "--series", path, "--by", "suffix", "--expect-revision", revision])
        .error("series_changed");
    let joined = show(path);
    assert_eq!(joined["ambiguous"], false);
    w.file(SECOND, "unreviewed");
    join(joined["revision"].as_str().unwrap()).error("series_changed");
    xllock(&["status", "--series", path]).error("series_ambiguous");
    assert_eq!(split(path).ok()["mode"], "split");
    assert_eq!(status(path)["base"], plain);
    assert_eq!(status(&w.arg(FIRST))["base"], FIRST);
}

#[test]
fn split_keeps_prior_history_and_new_edits_in_their_own_suffix() {
    let w = Work::new();
    w.file(FIRST, "a");
    let (a, b) = (&w.arg(FIRST), &w.arg(SECOND));
    let first_edit = run(&["--series", a], &["copy-base=+1"]);
    let newest = &first_edit.ok()["output"]["file"];
    w.file(SECOND, "b");
    split(b).ok();
    assert_eq!(status(a)["ledger"][0]["output"], *newest);
    assert_eq!(status(b)["ledger"], json!([]));
    let wrong = run(&["--series", b, "--base", FIRST], &["exit=9"]);
    assert_eq!(wrong.code, 2);
    assert_eq!(wrong.json["error"]["code"], "invalid_invocation");
    let held = OpenOptions::new().read(true).share_mode(0).open(a).unwrap();
    let other_edit = run(&["--series", b], &["copy-base=+2"]);
    let other = other_edit.ok()["output"]["file"].as_str().unwrap();
    assert_eq!(w.read(other), "b+2");
    assert!(other.ends_with("_하향.xlsx"));
    drop(held);
    assert_eq!(status(a)["base"], *newest);
    assert_eq!(status(a)["ledger"].as_array().unwrap().len(), 1);
    assert_eq!(status(b)["base"], other);
    assert_eq!(status(b)["ledger"].as_array().unwrap().len(), 1);
    let failed = run(&["--series", b], &["save=partial", "exit=7"]);
    assert_eq!(status(b)["staged"][0], failed.error("child_failed")["details"]["staged"]);
    assert_eq!(status(a)["staged"], json!([]));
    // A newly exported suffix is independent without a second decision.
    let third = "Plan_261201_0900_New_Case.xlsx";
    w.file(third, "c");
    assert_eq!(status(&w.arg("plan_261201_0900_new_case.XLSX"))["base"], third);
    assert_eq!(status(b)["base"], other);
}

#[test]
fn active_groups_can_publish_independently_but_cannot_be_regrouped() {
    let w = Work::new();
    w.file(FIRST, "a");
    w.file(SECOND, "b");
    let (a, b) = (&w.arg(FIRST), &w.arg(SECOND));
    split(a).ok();
    let mut human = launch(a);
    let turn = event(&mut human);
    assert_eq!(turn["base"], *a);
    xllock(&["series", "join", "--series", b]).error("locked");
    let waiter = spawn_waiter(command(&["--series", a, "--wait", "30", "--expect-base", FIRST], &["exit=9"]));
    wait_for("registered agent", || status(a)["waiters"].as_array().unwrap().len() == 1);
    let other = xllock(&["activity", "--series", b]);
    assert_eq!(other.ok()["manualRequested"], false);
    assert_eq!(other.ok()["lock"]["held"], false);
    assert_eq!(other.ok()["waiters"], json!([]));
    assert_eq!(xllock(&["wait", "--series", b, "--message", EDIT, "--timeout", "0"]).ok()["base"], SECOND);
    let writer = active(&w, b);
    std::fs::write(turn["staged"].as_str().unwrap(), "human").unwrap();
    send(&mut human, "closed");
    finish(human).ok();
    finish(waiter).error("base_moved");
    xllock(&["series", "join", "--series", a]).error("locked");
    w.file("release", "");
    finish(writer).ok();
    assert_eq!(w.read(status(a)["base"].as_str().unwrap()), "human");
    assert_eq!(w.read(status(b)["base"].as_str().unwrap()), "b+AI");
    xllock(&["series", "join", "--series", a]).ok();
    assert_eq!(status(a)["ledger"].as_array().unwrap().len(), 2);
}
