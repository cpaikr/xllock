//! Staging maintenance uses real locks and process boundaries, with placeholder bytes only.

use super::*;
use std::fmt::Write as _;
use std::fs;
use std::os::windows::fs::FileTimesExt as _;
use std::time::SystemTime;

const BASE: &str = "Lead_261201_0900.xlsx";
const LEDGER: &str = ".xllock/lead.xlsx.jsonl";
const POLICY: &str = ".xllock/staging-retention-v1";

fn cleanup(w: &Work, apply: bool) -> Run {
    let root = w.0.to_str().unwrap();
    if apply { xllock(&["cleanup", "--root", root, "--apply"]) } else { xllock(&["cleanup", "--root", root]) }
}

fn failed(w: &Work, step: &str) -> PathBuf {
    let failure = run(&["--series", &w.arg(BASE)], &[step, "exit=9"]);
    failure.error("child_failed")["details"]["staged"].as_str().unwrap().into()
}

fn backdate(path: &Path, days: u64) -> SystemTime {
    const FILE_WRITE_ATTRIBUTES: u32 = 0x100;
    const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
    let old = SystemTime::now() - Duration::from_secs(days * 86_400);
    OpenOptions::new()
        .access_mode(FILE_WRITE_ATTRIBUTES)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
        .open(path)
        .unwrap()
        .set_times(fs::FileTimes::new().set_created(old).set_modified(old))
        .unwrap();
    old
}

fn age(w: &Work, staged: &Path, days: u64) {
    backdate(staged.parent().unwrap(), days);
    let old = backdate(staged, days);
    let mut lines = w.ledger("lead.xlsx");
    let id = staged.parent().unwrap().file_name().unwrap().to_str().unwrap();
    let line = lines.iter_mut().find(|l| l["runId"] == id).unwrap();
    line["finishedAt"] = jiff::Timestamp::try_from(old).unwrap().to_string().into();
    let mut text = String::new();
    for line in lines {
        writeln!(text, "{line}").unwrap();
    }
    w.file(LEDGER, &text);
}

// The 50 ms maintenance pass may yield under load. Only retry a pass
// that explicitly reported unfinished work, just as the next edit would.
fn edit_until_scanned(w: &Work) -> usize {
    let mut prompts = 0;
    for _ in 0..5 {
        let done = run(&["--series", &w.arg(BASE)], &[]);
        prompts += done.json["warnings"].as_array().unwrap().iter().filter(|w| w["code"] == "staging_review").count();
        if done.ok()["staging"]["incomplete"] == false {
            return prompts;
        }
    }
    panic!("no maintenance pass completed");
}

#[test]
fn unchanged_output_does_not_accumulate() {
    let w = Work::new();
    w.file(BASE, "start");
    let series = w.arg(BASE);
    run(&["--series", &series], &["copy-base="]).ok();
    assert_eq!(fs::read_dir(w.path(".xllock/staging")).unwrap().count(), 0);
    for (signal, bytes, remains) in
        [("cancel", "start", true), ("unchanged", "start", false), ("unchanged", "later", true)]
    {
        let mut human = launch(&series);
        let turn = event(&mut human);
        assert_eq!(turn["cleanup"], true);
        let staged = Path::new(turn["staged"].as_str().unwrap());
        fs::write(staged, bytes).unwrap();
        send(&mut human, signal);
        let done = finish(human);
        assert_eq!(done.ok()["state"], "cancelled");
        if remains {
            assert_eq!(fs::read_to_string(staged).unwrap(), bytes);
            if signal == "unchanged" {
                assert!(done.json["warnings"].as_array().unwrap().iter().any(|w| w["code"] == "staging_unverified"));
                assert_eq!(status(&series)["unpublishedEdits"][0]["staged"], turn["staged"]);
            }
        } else {
            assert!(!staged.parent().unwrap().exists());
        }
        assert_eq!(w.files(), [BASE]);
        assert_eq!(w.read(BASE), "start");
    }
}

#[test]
fn old_unique_save_prompts_once_across_successful_edits() {
    let w = Work::new();
    w.file(BASE, "start");
    let staged = failed(&w, "save=draft");
    backdate(&w.file(POLICY, ""), 20);
    age(&w, &staged, 8);
    for expected in [1, 0] {
        assert_eq!(edit_until_scanned(&w), expected);
        assert_eq!(fs::read(&staged).unwrap(), b"draft");
    }
}

#[test]
fn unique_save_expires_after_fourteen_days_and_a_full_upgrade_grace_period() {
    let w = Work::new();
    w.file(BASE, "start");
    let staged = failed(&w, "save=draft");
    age(&w, &staged, 30);
    assert_eq!(cleanup(&w, false).ok()["eligibleBytes"], 0);
    assert!(!w.path(POLICY).exists());
    assert_eq!(cleanup(&w, true).ok()["removedBytes"], 0);
    backdate(&w.path(POLICY), 13);
    assert_eq!(cleanup(&w, true).ok()["removedBytes"], 0);
    backdate(&w.path(POLICY), 15);
    age(&w, &staged, 13);
    assert_eq!(cleanup(&w, true).ok()["removedBytes"], 0);
    age(&w, &staged, 15);
    assert_eq!(cleanup(&w, false).ok()["eligibleBytes"], 5);
    assert_eq!(fs::read(&staged).unwrap(), b"draft");
    edit_until_scanned(&w);
    assert!(!staged.parent().unwrap().exists());
    assert_eq!(w.read(BASE), "start");
}

#[test]
fn expiry_distinguishes_missing_history_from_a_broken_ledger() {
    let w = Work::new();
    w.file(BASE, "start");
    let staged = failed(&w, "save=draft");
    backdate(&w.file(POLICY, ""), 20);
    age(&w, &staged, 15);
    w.file(LEDGER, "{");
    assert_eq!(cleanup(&w, true).ok()["removedBytes"], 0);
    fs::remove_file(w.path(LEDGER)).unwrap();
    let held = fs::File::open(&staged).unwrap();
    assert_eq!(cleanup(&w, true).ok()["removedBytes"], 0);
    drop(held);
    assert_eq!(cleanup(&w, true).ok()["removedBytes"], 5);
    assert!(!staged.exists());
    assert_eq!(w.read(BASE), "start");
}

#[test]
fn expiry_uses_the_latest_of_session_finish_run_creation_and_copy_times() {
    let w = Work::new();
    w.file(BASE, "start");
    let staged = failed(&w, "save=draft");
    backdate(&w.file(POLICY, ""), 20);
    backdate(staged.parent().unwrap(), 20);
    backdate(&staged, 20);
    // The session finished now, even though both file system timestamps are old.
    assert_eq!(cleanup(&w, true).ok()["removedBytes"], 0);
    age(&w, &staged, 20);
    backdate(staged.parent().unwrap(), 1);
    assert_eq!(cleanup(&w, true).ok()["removedBytes"], 0);
    backdate(staged.parent().unwrap(), 20);
    // A new copy can inherit last-write time from a much older original.
    let file = OpenOptions::new().write(true).open(&staged).unwrap();
    file.set_times(fs::FileTimes::new().set_created(SystemTime::now())).unwrap();
    drop(file);
    assert_eq!(cleanup(&w, true).ok()["removedBytes"], 0);
    backdate(&staged, 20);
    assert_eq!(cleanup(&w, true).ok()["removedBytes"], 5);
}

#[test]
fn an_unrecorded_save_as_draft_expires_but_an_unrelated_directory_does_not() {
    let w = Work::new();
    w.file(BASE, "start");
    let mut human = launch(&w.arg(BASE));
    let turn = event(&mut human);
    let staged = Path::new(turn["staged"].as_str().unwrap());
    fs::write(staged, "draft").unwrap();
    send(&mut human, "cancel");
    finish(human).ok();
    assert!(!w.path(LEDGER).exists());
    let unknown = w.path(".xllock/staging/misc");
    fs::create_dir(&unknown).unwrap();
    let other = unknown.join(BASE);
    fs::write(&other, "other").unwrap();
    for path in [&w.file(POLICY, ""), staged, staged.parent().unwrap(), &other, &unknown] {
        backdate(path, 20);
    }
    assert_eq!(cleanup(&w, true).ok()["removedBytes"], 5);
    assert!(!staged.exists());
    assert_eq!(fs::read(other).unwrap(), b"other");
    assert_eq!(w.read(BASE), "start");
}

#[test]
fn preview_preserves_files_and_duplicates_leave_immediately_on_apply_or_next_edit() {
    for automatic in [true, false] {
        let w = Work::new();
        w.file(BASE, "start");
        let staged = failed(&w, "copy-base=");
        assert!(!w.path(POLICY).exists());
        let before = w.read(LEDGER);
        let preview = cleanup(&w, false);
        let item = &preview.ok()["items"][0];
        assert_eq!(item["path"], staged.to_str().unwrap());
        assert_eq!(item["state"], "eligible", "{}", preview.json);
        assert_eq!(w.read(LEDGER), before);
        assert_eq!(fs::read(&staged).unwrap(), b"start");
        if automatic {
            edit_until_scanned(&w);
        } else {
            let applied = cleanup(&w, true);
            assert_eq!(applied.ok()["removedBytes"], 5, "{}", applied.json);
            assert_eq!(applied.ok()["items"][0]["state"], "removed");
        }
        assert!(!staged.exists());
        assert_eq!(w.read(BASE), "start");
        assert_eq!(cleanup(&w, true).ok()["removedBytes"], 0);
    }
}

#[test]
fn edits_and_locks_invalidate_a_previous_preview() {
    let w = Work::new();
    w.file(BASE, "start");
    let staged = failed(&w, "copy-base=");
    age(&w, &staged, 8);
    assert_eq!(cleanup(&w, false).ok()["items"][0]["state"], "eligible");
    for path in [&staged, &w.path(BASE)] {
        let writer = OpenOptions::new().read(true).write(true).share_mode(1).open(path).unwrap();
        assert_eq!(cleanup(&w, true).ok()["removedBytes"], 0);
        assert!(staged.exists());
        drop(writer);
    }
    w.file(BASE, "other");
    assert_eq!(cleanup(&w, true).ok()["removedBytes"], 0);
    assert_eq!(fs::read(&staged).unwrap(), b"start");
    fs::write(&staged, "other").unwrap();
    age(&w, &staged, 8);
    // The staged copy now matches a member, but no longer matches its recorded digest.
    assert_eq!(cleanup(&w, true).ok()["removedBytes"], 0);
    assert_eq!(fs::read(&staged).unwrap(), b"other");
}

#[test]
fn staging_only_matches_and_unknown_history_survive() {
    let w = Work::new();
    w.file(BASE, "start");
    let a = failed(&w, "save=draft");
    let b = failed(&w, "save=draft");
    age(&w, &a, 8);
    age(&w, &b, 8);
    assert_eq!(cleanup(&w, true).ok()["removedBytes"], 0);
    assert_eq!(fs::read(&a).unwrap(), b"draft");
    assert_eq!(fs::read(&b).unwrap(), b"draft");
    w.file(BASE, "draft");
    let ledger = w.read(LEDGER);
    for text in [format!("{ledger}{{"), String::new()] {
        w.file(LEDGER, &text);
        assert_eq!(cleanup(&w, true).ok()["removedBytes"], 0);
        assert_eq!(fs::read(&a).unwrap(), b"draft");
        assert_eq!(fs::read(&b).unwrap(), b"draft");
    }
}

#[test]
fn active_manual_session_protects_old_duplicates_and_pending_checkpoint() {
    let w = Work::new();
    w.file(BASE, "start");
    let staged = failed(&w, "copy-base=");
    age(&w, &staged, 8);
    let mut human = launch(&w.arg(BASE));
    let turn = event(&mut human);
    let working = Path::new(turn["staged"].as_str().unwrap());
    let checkpoint = Path::new(turn["checkpoint"].as_str().unwrap());
    fs::write(working, "start").unwrap();
    assert_eq!(cleanup(&w, true).ok()["removedBytes"], 0);
    assert_eq!(fs::read(working).unwrap(), b"start");
    assert!(checkpoint.parent().unwrap().is_dir());
    assert!(staged.exists());
    send(&mut human, "cancel");
    finish(human).ok();
}

#[test]
fn even_a_matching_unpublished_edit_gets_seven_days_after_its_expiry_warning() {
    let w = Work::new();
    w.file(BASE, "start");
    let series = w.arg(BASE);
    let mut human = launch(&series);
    let turn = event(&mut human);
    let staged = Path::new(turn["staged"].as_str().unwrap());
    fs::write(staged, "draft").unwrap();
    drop(human.stdin.take());
    finish(human).ok();
    age(&w, staged, 20);
    backdate(&w.file(POLICY, ""), 21);
    let id = staged.parent().unwrap().file_name().unwrap().to_str().unwrap();
    let warning = w.path(&format!(".xllock/staging-warning-{id}"));
    w.file("Lead_261201_0930.xlsx", "draft");
    assert_eq!(cleanup(&w, false).ok()["eligibleBytes"], 0);
    assert!(!warning.exists());
    let result = cleanup(&w, true);
    assert_eq!(result.ok()["removedBytes"], 0);
    assert!(
        result.json["warnings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item["code"] == "staging_expiry" && item["message"].as_str().unwrap().contains(id)),
        "{}",
        result.json
    );
    backdate(&warning, 6);
    assert_eq!(cleanup(&w, true).ok()["removedBytes"], 0);
    run(&["--series", &series], &[]).ok();
    assert_eq!(fs::read(staged).unwrap(), b"draft");
    assert_eq!(status(&series)["unpublishedEdits"][0]["staged"], turn["staged"]);
    // A save after the original warning must start a fresh warning period.
    backdate(&warning, 25);
    let renewed = cleanup(&w, true);
    assert_eq!(renewed.ok()["removedBytes"], 0);
    assert!(renewed.json["warnings"].as_array().unwrap().iter().any(|item| item["code"] == "staging_expiry"));
    assert!(warning.metadata().unwrap().modified().unwrap() > staged.metadata().unwrap().modified().unwrap());
    backdate(&warning, 8);
    assert_eq!(cleanup(&w, true).ok()["removedBytes"], 5);
    assert!(!staged.exists());
    assert_eq!(status(&series)["unpublishedEdits"], serde_json::json!([]));
    assert_eq!(w.read("Lead_261201_0930.xlsx"), "draft");
}

#[test]
fn recent_changes_and_hard_links_block_expiry() {
    let w = Work::new();
    w.file(BASE, "start");
    let staged = failed(&w, "save=draft");
    backdate(&w.file(POLICY, ""), 20);
    age(&w, &staged, 15);
    fs::write(&staged, "draft").unwrap();
    assert_eq!(cleanup(&w, true).ok()["removedBytes"], 0);
    assert!(staged.exists());
    age(&w, &staged, 15);
    let link = w.path("alias");
    fs::hard_link(&staged, &link).unwrap();
    assert_eq!(cleanup(&w, true).ok()["removedBytes"], 0);
    assert_eq!(fs::read(&staged).unwrap(), b"draft");
    assert_eq!(fs::read(link).unwrap(), b"draft");
}

#[test]
fn a_different_suffix_is_not_a_survivor_after_split() {
    let w = Work::new();
    w.file(BASE, "start");
    let staged = failed(&w, "save=draft");
    age(&w, &staged, 8);
    w.file("Lead_261201_0901_other.xlsx", "draft");
    assert_eq!(cleanup(&w, true).ok()["removedBytes"], 0);
    xllock(&["series", "split", "--by", "suffix", "--series", &w.arg(BASE)]).ok();
    assert_eq!(cleanup(&w, true).ok()["removedBytes"], 0);
    assert_eq!(fs::read(&staged).unwrap(), b"draft");
}

#[test]
fn orphan_and_mixed_directories_are_never_swept() {
    let w = Work::new();
    w.file(BASE, "start");
    let staged = failed(&w, "copy-base=");
    age(&w, &staged, 8);
    let unknown = staged.parent().unwrap().join("notes.txt");
    fs::write(&unknown, "keep").unwrap();
    let empty = w.path(".xllock/staging/20261201-100000-000-9999");
    fs::create_dir(&empty).unwrap();
    let result = cleanup(&w, true);
    assert_eq!(result.ok()["emptyDirectories"], 1);
    assert!(empty.is_dir());
    assert!(staged.is_file());
    assert_eq!(fs::read(unknown).unwrap(), b"keep");
}

#[test]
fn refused_second_checkpoint_expires_under_its_original_staging_name() {
    let w = Work::new();
    w.file(BASE, "start");
    let mut human = launch(&w.arg(BASE));
    let turn = event(&mut human);
    fs::write(turn["checkpoint"].as_str().unwrap(), "first").unwrap();
    send(&mut human, "checkpoint");
    let first = event(&mut human);
    assert_eq!(first["published"], true);
    let second = Path::new(first["checkpoint"].as_str().unwrap());
    fs::write(second, "second").unwrap();
    let held = OpenOptions::new().read(true).write(true).share_mode(1).open(w.path(BASE)).unwrap();
    send(&mut human, "checkpoint");
    let reply = event(&mut human);
    assert_eq!(reply["error"]["code"], "publish_failed", "{reply}");
    drop(held);
    send(&mut human, "cancel");
    finish(human).ok();
    age(&w, second, 15);
    backdate(&w.file(POLICY, ""), 20);
    assert_eq!(cleanup(&w, true).ok()["removedBytes"], 6);
    assert!(!second.exists());
    assert_eq!(w.read(first["output"]["file"].as_str().unwrap()), "first");
}

#[test]
fn preview_and_apply_obey_the_same_depth_and_keep_exclusions() {
    let w = Work::new();
    let root = w.0.to_str().unwrap();
    let deep = "d/".repeat(13);
    for folder in ["", "d/", deep.as_str(), ".hidden/"] {
        let staging = w.path(&format!("{folder}.xllock/staging/20261201-120000-000-1000"));
        fs::create_dir_all(staging).unwrap();
    }
    let preview = cleanup(&w, false);
    assert_eq!(preview.ok()["emptyDirectories"], 2);
    assert_eq!(preview.ok()["incomplete"], true);
    assert!(preview.json["warnings"][0]["message"].as_str().unwrap().contains("depth of 12"));
    for (depth, count) in [("0", 1), ("1", 2), ("unlimited", 3)] {
        let preview = xllock(&["cleanup", "--root", root, "--max-depth", depth]);
        assert_eq!(preview.ok()["emptyDirectories"], count);
        assert_eq!(preview.ok()["incomplete"], count < 3);
    }
    assert!(!w.path(POLICY).exists());
    for (depth, count) in [("0", 1), ("1", 2), ("unlimited", 3)] {
        let applied = xllock(&["cleanup", "--root", root, "--apply", "--max-depth", depth]);
        assert_eq!(applied.ok()["emptyDirectories"], count);
        assert!(w.path(POLICY).is_file());
        assert_eq!(w.path(&format!("d/{POLICY}")).is_file(), count >= 2);
        assert_eq!(w.path(&format!("{deep}{POLICY}")).is_file(), count == 3);
        assert!(!w.path(&format!(".hidden/{POLICY}")).exists());
    }
}

#[test]
fn invalid_depth_is_a_usage_error() {
    for command in ["audit", "cleanup"] {
        for depth in ["-1", "1.5", "all", "18446744073709551616"] {
            let result = xllock(&[command, "--max-depth", depth]);
            assert_eq!(result.code, 2);
            assert_eq!(result.json["error"]["code"], "invalid_invocation");
        }
    }
}
