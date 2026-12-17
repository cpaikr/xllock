//! An Explorer edit that ends without becoming a version stays visible
//! until a writer accounts for it.

use super::*;
use serde_json::json;

const BASE: &str = "Lead_991201_0900.xlsx";
const KEY: &str = "lead.xlsx";

fn warned(json: &Value) -> bool {
    json["warnings"].as_array().unwrap().iter().any(|w| w["code"] == "unpublished_edit")
}

fn wait(series: &str) -> Value {
    xllock(&["wait", "--series", series, "--message", "plan", "--timeout", "0"]).json
}

/// Starts an edit, saves `bytes` and loses the launcher. Returns the turn.
fn lose(series: &str, bytes: &str) -> Value {
    let mut human = launch(series);
    let turn = event(&mut human);
    std::fs::write(turn["staged"].as_str().unwrap(), bytes).unwrap();
    drop(human.stdin.take());
    assert_eq!(finish(human).ok()["state"], "cancelled");
    turn
}

#[test]
fn a_lost_edit_is_reported_until_a_successful_run_resolves_it() {
    let w = Work::new();
    w.file(BASE, "start");
    let series = &w.arg(BASE);
    let turn = lose(series, "start+User");

    let line = &w.ledger(KEY)[0];
    assert_eq!(line["outcome"], "abandoned");
    assert_eq!(line["childExitCode"], Value::Null);
    let id = line["runId"].as_str().unwrap().to_owned();
    let seen = status(series);
    assert_eq!(seen["base"], BASE);
    let edit = &seen["unpublishedEdits"][0];
    assert_eq!((&edit["runId"], &edit["staged"], &edit["base"]), (&json!(id), &turn["staged"], &json!(BASE)));
    let waited = wait(series);
    assert!(warned(&waited), "{waited}");
    assert!(waited["warnings"][0]["message"].as_str().unwrap().contains(&id));

    // A run that does not account for it publishes, and the warning stays.
    let ignoring = run(&["--series", series], &["copy-base=+AI"]);
    ignoring.ok();
    assert!(warned(&ignoring.json));
    assert!(warned(&wait(series)));
    // A failed run resolves nothing.
    run(&["--series", series, "--resolves", &id], &["exit=9"]).error("child_failed");
    assert!(warned(&wait(series)));
    let unknown = run(&["--series", series, "--resolves", "nope"], &["copy-base=+x"]);
    assert_eq!((unknown.code, &unknown.json["error"]["details"]["resolves"]), (2, &json!("nope")));

    let resolving = run(&["--series", series, "--resolves", &id], &["copy-base=+User"]);
    resolving.ok();
    assert!(!warned(&resolving.json));
    assert!(!warned(&wait(series)));
    assert_eq!(status(series)["unpublishedEdits"], json!([]));
    // The working copy is never deleted.
    assert_eq!(std::fs::read(turn["staged"].as_str().unwrap()).unwrap(), b"start+User");
    // Resolving twice would apply the same edit twice.
    assert_eq!(run(&["--series", series, "--resolves", &id], &["copy-base=+User"]).code, 2);
}

#[test]
fn a_copy_saved_while_the_resolving_run_works_stays_unresolved() {
    let w = Work::new();
    w.file(BASE, "start");
    let series = &w.arg(BASE);
    let turn = lose(series, "start+User");
    let staged = turn["staged"].as_str().unwrap();
    let id = status(series)["unpublishedEdits"][0]["runId"].as_str().unwrap().to_owned();

    // The person saves the copy again after the run checked it.
    let later = format!("append={staged}|more");
    let resolving = run(&["--series", series, "--resolves", &id], &[&later, "copy-base=+User"]);
    assert_eq!(resolving.ok()["output"]["published"], true);
    assert!(warned(&resolving.json), "{}", resolving.json);
    assert_eq!(w.ledger(KEY).last().unwrap()["resolves"], Value::Null);
    assert_eq!(status(series)["unpublishedEdits"][0]["runId"], json!(id));
}

#[test]
fn a_declined_edit_is_resolved_without_a_new_version_or_by_deleting_the_copy() {
    let w = Work::new();
    w.file(BASE, "start");
    let series = &w.arg(BASE);
    lose(series, "start+1");
    let turn = lose(series, "start+2");
    let seen = status(series);
    assert_eq!(seen["unpublishedEdits"].as_array().unwrap().len(), 2);
    let first = seen["unpublishedEdits"][0]["runId"].as_str().unwrap();
    assert_eq!(run(&["--series", series, "--resolves", first], &[]).ok()["output"]["published"], false);
    std::fs::remove_file(turn["staged"].as_str().unwrap()).unwrap();
    assert!(!warned(&wait(series)));
    assert_eq!(w.files(), [BASE]);
}

#[test]
fn unchanged_and_cancelled_edits_are_not_reported_but_a_copy_still_open_is() {
    let w = Work::new();
    w.file(BASE, "start");
    let series = &w.arg(BASE);
    lose(series, "start");
    let mut human = launch(series);
    let turn = event(&mut human);
    std::fs::write(turn["staged"].as_str().unwrap(), "saved as elsewhere").unwrap();
    send(&mut human, "cancel");
    finish(human).ok();
    assert_eq!(status(series)["unpublishedEdits"], json!([]));
    assert!(!w.path(".xllock").join(format!("{KEY}.jsonl")).exists());

    // Excel outlives the launcher and may still save.
    let mut human = launch(series);
    let turn = event(&mut human);
    let staged = turn["staged"].as_str().unwrap();
    std::fs::write(staged, "start").unwrap();
    let excel = OpenOptions::new().read(true).write(true).share_mode(1).open(staged).unwrap();
    drop(human.stdin.take());
    finish(human).ok();
    let edits = &status(series)["unpublishedEdits"];
    assert_eq!(edits[0]["staged"], turn["staged"]);
    // It may yet be saved, so it cannot be settled until it is closed.
    let resolve = || run(&["--series", series, "--resolves", edits[0]["runId"].as_str().unwrap()], &[]);
    assert_eq!(resolve().error("open_elsewhere")["details"]["open"][0]["file"], turn["staged"]);
    drop(excel);
    resolve().ok();
}

#[test]
fn a_refused_close_is_reported_but_a_refused_checkpoint_is_not() {
    let w = Work::new();
    w.file("Lead_991201_0800.xlsx", "older");
    w.file(BASE, "start");
    let series = &w.arg(BASE);
    let mut human = launch(series);
    let turn = event(&mut human);
    std::fs::write(turn["staged"].as_str().unwrap(), "start+User").unwrap();
    std::fs::copy(turn["staged"].as_str().unwrap(), turn["checkpoint"].as_str().unwrap()).unwrap();
    let older = OpenOptions::new().read(true).write(true).share_mode(1).open(w.path("Lead_991201_0800.xlsx")).unwrap();
    send(&mut human, "checkpoint");
    assert_eq!(event(&mut human)["error"]["code"], "publish_failed");
    assert_eq!(status(series)["unpublishedEdits"], json!([]));
    send(&mut human, "closed");
    finish(human).error("publish_failed");
    drop(older);
    let edits = &status(series)["unpublishedEdits"];
    assert_eq!((edits.as_array().unwrap().len(), &edits[0]["staged"]), (1, &turn["staged"]));
}

#[test]
fn a_launcher_lost_during_a_checkpoint_leaves_the_edit_reported() {
    let w = Work::new();
    w.file(BASE, "start");
    let series = &w.arg(BASE);
    let mut human = launch(series);
    let turn = event(&mut human);
    std::fs::write(turn["staged"].as_str().unwrap(), "start+User").unwrap();
    // The reply to the checkpoint has nowhere to go.
    drop(human.stderr.take());
    send(&mut human, "checkpoint");
    assert_eq!(finish(human).ok()["state"], "cancelled");
    assert_eq!(status(series)["unpublishedEdits"][0]["staged"], turn["staged"]);
}

#[test]
fn a_resolution_outlives_a_later_split_of_the_group() {
    let w = Work::new();
    let review = &w.file("Lead_991201_0800_review.xlsx", "start").display().to_string();
    let plain = "Lead_991201_0700.xlsx";
    w.file(plain, "older");
    let decide = |action: &[&str]| {
        let revision = xllock(&["series", "show", "--series", review]).ok()["revision"].as_str().unwrap().to_owned();
        xllock(&[&["series"], action, &["--series", review, "--expect-revision", &revision]].concat()).ok();
    };
    decide(&["join"]);
    lose(review, "start+User");
    let id = status(review)["unpublishedEdits"][0]["runId"].as_str().unwrap().to_owned();
    run(&["--series", review, "--base", plain, "--resolves", &id], &["copy-base=+User"]).ok();
    decide(&["split", "--by", "suffix"]);
    assert_eq!(status(review)["unpublishedEdits"], json!([]));
}

#[test]
fn the_locked_hint_names_the_wait_command_and_says_when_a_person_holds_it() {
    let w = Work::new();
    w.file(BASE, "start");
    let series = &w.arg(BASE);
    let mut human = launch(series);
    event(&mut human);
    let refused = run(&["--series", series, "--wait", "0"], &["copy-base=+AI"]);
    let hint = refused.error("locked")["hint"].as_str().unwrap();
    assert!(hint.contains("a person is editing"), "{hint}");
    assert!(hint.contains(&format!("xllock wait --series \"{series}\"")), "{hint}");
    send(&mut human, "cancel");
    finish(human).ok();
}
