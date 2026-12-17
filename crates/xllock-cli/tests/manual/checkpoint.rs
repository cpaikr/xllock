//! The `checkpoint` request: the launcher saves the working copy, copies it
//! to the announced path and asks for it to be published while editing
//! continues. A future base stamp makes every next name predictable.

use super::*;
use serde_json::json;

const BASE: &str = "Lead_991201_0900.xlsx";
const KEY: &str = "lead.xlsx";

/// Excel saving the working copy, then the launcher copying it.
fn save(turn: &Value, bytes: &str) {
    std::fs::write(turn["staged"].as_str().unwrap(), bytes).unwrap();
}

fn checkpoint(human: &mut Child, turn: &Value) -> Value {
    std::fs::copy(turn["staged"].as_str().unwrap(), turn["checkpoint"].as_str().unwrap()).unwrap();
    send(human, "checkpoint");
    let reply = event(human);
    assert_eq!(reply["event"], "checkpoint", "{reply}");
    reply
}

/// The next turn's view: what the launcher compares and copies to next.
fn advance(turn: &mut Value, reply: &Value) {
    turn["sha256"] = reply["sha256"].clone();
    turn["base"] = reply["base"].clone();
    turn["checkpoint"] = reply["checkpoint"].clone();
}

fn published(ledger: &[Value]) -> Vec<&str> {
    ledger.iter().filter(|l| l["outcome"] == "published").map(|l| l["output"].as_str().unwrap()).collect()
}

#[test]
fn checkpoints_continue_the_edit_and_close_publishes_only_later_changes() {
    for later_change in [true, false] {
        let w = Work::new();
        w.file(BASE, "start");
        let series = &w.arg(BASE);
        let mut human = launch(series);
        let mut turn = event(&mut human);
        assert_eq!(turn["event"], "edit");
        let staged = turn["staged"].as_str().unwrap().to_owned();

        save(&turn, "start+A");
        let reply = checkpoint(&mut human, &turn);
        assert_eq!(reply["published"], true, "{reply}");
        assert_eq!(reply["output"]["file"], "Lead_991201_0901.xlsx");
        assert_eq!(reply["base"], w.arg("Lead_991201_0901.xlsx"));
        assert_eq!(reply["nextOutput"], w.arg("Lead_991201_0902.xlsx"));
        assert_ne!(reply["checkpoint"], turn["checkpoint"]);
        assert_eq!(w.read("Lead_991201_0901.xlsx"), "start+A");
        // The working copy stays where Excel has it, unchanged.
        assert_eq!(std::fs::read(&staged).unwrap(), b"start+A");
        advance(&mut turn, &reply);

        let held = status(series);
        assert_eq!(held["base"], "Lead_991201_0901.xlsx");
        assert_eq!(held["lock"]["holder"]["base"], "Lead_991201_0901.xlsx");
        assert_eq!(held["lock"]["holder"]["output"], "Lead_991201_0902.xlsx");
        assert_eq!(held["lock"]["holder"]["staged"], staged.as_str());
        assert_eq!(held["staged"], json!([]));
        assert!(w.files().contains(&"Lead_991201_0902 [편집중 - 사용자].txt".to_owned()), "{:?}", w.files());

        if later_change {
            save(&turn, "start+A+B");
        }
        send(&mut human, "closed");
        let done = finish(human);
        let result = done.ok();
        assert_eq!(result["checkpoints"], json!([w.arg("Lead_991201_0901.xlsx")]));
        assert_eq!(result["base"]["file"], "Lead_991201_0901.xlsx");
        assert_eq!(result["output"]["published"], later_change);
        let ledger = w.ledger(KEY);
        if later_change {
            assert_eq!(w.files(), [BASE, "Lead_991201_0901.xlsx", "Lead_991201_0902.xlsx"]);
            assert_eq!(w.read("Lead_991201_0902.xlsx"), "start+A+B");
            assert_eq!(published(&ledger), ["Lead_991201_0901.xlsx", "Lead_991201_0902.xlsx"]);
        } else {
            // No duplicate version; the unchanged working copy stays in staging.
            assert_eq!(w.files(), [BASE, "Lead_991201_0901.xlsx"]);
            assert!(done.json["warnings"].as_array().unwrap().iter().any(|x| x["code"] == "unchanged_output"));
            assert_eq!(published(&ledger), ["Lead_991201_0901.xlsx"]);
        }
        assert_eq!(ledger[0]["base"], BASE);
        assert_eq!(ledger.last().unwrap()["base"], "Lead_991201_0901.xlsx");
        assert_ne!(ledger[0]["runId"], ledger.last().unwrap()["runId"]);
        let after = status(series);
        assert_eq!(after["lock"]["held"], false);
        assert_eq!(after["manualRequested"], false);
        assert_eq!(after["ledger"].as_array().unwrap().len(), ledger.len());
    }
}

#[test]
fn checkpoints_in_one_minute_get_increasing_names_and_repeats_publish_nothing() {
    let w = Work::new();
    w.file(BASE, "start");
    let series = &w.arg(BASE);
    let mut human = launch(series);
    let mut turn = event(&mut human);
    let mut names = Vec::new();
    for edit in ["+1", "+2", "+2", "+3"] {
        let bytes = format!("start{edit}");
        save(&turn, &bytes);
        let reply = checkpoint(&mut human, &turn);
        if reply["published"] == true {
            names.push(reply["output"]["file"].as_str().unwrap().to_owned());
        } else {
            // The repeat equals the base; its copy stays, nothing moves.
            assert!(reply["error"].is_null(), "{reply}");
            assert_eq!(reply["base"], turn["base"]);
            assert!(reply["warnings"].as_array().unwrap().iter().any(|x| x["code"] == "unchanged_output"));
        }
        advance(&mut turn, &reply);
    }
    assert_eq!(names, ["Lead_991201_0901.xlsx", "Lead_991201_0902.xlsx", "Lead_991201_0903.xlsx"]);
    assert_eq!(w.read("Lead_991201_0903.xlsx"), "start+3");
    send(&mut human, "cancel");
    let done = finish(human);
    assert_eq!(done.ok()["state"], "cancelled");
    // The unused folder for a next copy does not outlive the edit.
    assert!(!Path::new(turn["checkpoint"].as_str().unwrap()).parent().unwrap().exists());
    assert_eq!(done.ok()["checkpoints"].as_array().unwrap().len(), 3);
    assert_eq!(w.ledger(KEY).iter().filter(|l| l["outcome"] == "no_output").count(), 1);
}

#[test]
fn both_locks_stay_held_across_a_checkpoint() {
    let w = Work::new();
    w.file(BASE, "start");
    let series = &w.arg(BASE);
    let mut human = launch(series);
    let turn = event(&mut human);
    run(&["--series", series, "--wait", "0"], &["copy-base=+AI"]).error("locked");
    save(&turn, "start+A");
    // A writer queued during the checkpoint must still be waiting after it.
    let queued = spawn(&["--series", series, "--wait", "30"], &["copy-base=+AI"]);
    let reply = checkpoint(&mut human, &turn);
    assert_eq!(reply["published"], true);
    for _ in 0..5 {
        run(&["--series", series, "--wait", "0"], &["copy-base=+AI"]).error("locked");
        assert_eq!(status(series)["manualRequested"], true);
    }
    let mut queued = queued;
    assert!(queued.try_wait().unwrap().is_none());
    save(&turn, "start+A+B");
    send(&mut human, "closed");
    let last = finish(human).ok()["output"]["file"].as_str().unwrap().to_owned();
    // The queued writer edits the person's final version, never a checkpoint.
    let ai = finish(queued);
    assert_eq!(w.read(ai.ok()["output"]["file"].as_str().unwrap()), "start+A+B+AI");
    assert_eq!(ai.ok()["base"]["file"], last.as_str());
}

#[test]
fn refused_checkpoints_lose_nothing_and_editing_continues() {
    let w = Work::new();
    w.file("Lead_991201_0800.xlsx", "older");
    w.file(BASE, "start");
    let series = &w.arg(BASE);
    let mut human = launch(series);
    let mut turn = event(&mut human);

    // Another program has an older member open: refused, retry later works.
    save(&turn, "start+A");
    let older = OpenOptions::new().read(true).write(true).share_mode(1).open(w.path("Lead_991201_0800.xlsx")).unwrap();
    let reply = checkpoint(&mut human, &turn);
    assert_eq!(reply["published"], false);
    assert_eq!(reply["error"]["code"], "publish_failed", "{reply}");
    let kept = reply["error"]["details"]["staged"].as_str().unwrap().to_owned();
    assert_eq!(kept, turn["checkpoint"].as_str().unwrap());
    assert_eq!(std::fs::read(&kept).unwrap(), b"start+A");
    assert_eq!(reply["base"], turn["base"]);
    assert_eq!(reply["sha256"], turn["sha256"]);
    drop(older);
    advance(&mut turn, &reply);
    let reply = checkpoint(&mut human, &turn);
    assert_eq!(reply["published"], true, "{reply}");
    advance(&mut turn, &reply);
    let checkpointed = reply["output"]["file"].as_str().unwrap().to_owned();

    // Someone writes to the checkpoint outside xllock: every later
    // publication refuses, and both copies stay for comparison.
    w.file(&checkpointed, "start+A+Other");
    save(&turn, "start+A+B");
    let reply = checkpoint(&mut human, &turn);
    assert_eq!(reply["error"]["code"], "base_modified", "{reply}");
    assert_eq!(reply["base"], turn["base"]);
    send(&mut human, "closed");
    let done = finish(human);
    assert_eq!(done.error("base_modified")["details"]["staged"], turn["staged"]);
    assert_eq!(std::fs::read(turn["staged"].as_str().unwrap()).unwrap(), b"start+A+B");
    assert_eq!(w.read(&checkpointed), "start+A+Other");
    assert_eq!(w.files(), ["Lead_991201_0800.xlsx", BASE, checkpointed.as_str()]);
    // The refused copies are leftovers once the edit is over.
    assert_eq!(status(series)["staged"].as_array().unwrap().len(), 3);
}

#[test]
fn a_lost_pipe_after_a_checkpoint_keeps_it_and_publishes_nothing_more() {
    let w = Work::new();
    w.file(BASE, "start");
    let series = &w.arg(BASE);
    for kill in [false, true] {
        let mut human = launch(series);
        let turn = event(&mut human);
        save(&turn, &format!("start+{kill}"));
        let reply = checkpoint(&mut human, &turn);
        assert_eq!(reply["published"], true);
        save(&turn, "unpublished");
        if kill {
            human.kill().unwrap();
            human.wait().unwrap();
        } else {
            drop(human.stdin.take());
            assert_eq!(finish(human).ok()["state"], "cancelled");
        }
        let after = status(series);
        assert_eq!((after["lock"]["held"].as_bool(), after["manualRequested"].as_bool()), (Some(false), Some(false)));
        assert_eq!(after["base"], reply["output"]["file"]);
        assert!(after["staged"].as_array().unwrap().iter().any(|p| p == &turn["staged"]));
    }
    assert_eq!(w.files().len(), 3);
}
