use super::*;

// Use a future stamp so the proposed name also tests next-minute rollover.
const BASE: &str = "리드 (Q3)_991201_2359.xlsx";
const MARKER: &str = "리드 (Q3)_991202_0000 [편집중 - 사용자].txt";

#[test]
fn marker_lasts_through_the_edit_only_even_if_the_broker_dies() {
    for end in ["cancel", "closed", "kill"] {
        let w = Work::new();
        w.file(BASE, "base");
        let series = &w.arg(BASE);
        let mut human = launch(series);
        let turn = event(&mut human);
        assert_eq!(turn["event"], "edit");
        assert_eq!(w.files(), [BASE, MARKER]);
        assert!(w.read(MARKER).contains("xllock 작업 현황"));
        assert_eq!(status(series)["base"], BASE);
        if end == "kill" {
            human.kill().unwrap();
            human.wait().unwrap();
        } else {
            if end == "closed" {
                std::fs::write(turn["staged"].as_str().unwrap(), "changed").unwrap();
            }
            send(&mut human, end);
            finish(human).ok();
        }
        assert!(!w.files().contains(&MARKER.to_owned()));
        assert_eq!(w.files().len(), if end == "closed" { 2 } else { 1 });
    }
}

#[test]
fn preexisting_marker_is_never_modified_and_does_not_block_edits() {
    let w = Work::new();
    w.file(BASE, "base");
    w.file(MARKER, "personal notes");
    let mut human = launch(&w.arg(BASE));
    let turn = event(&mut human);
    assert_eq!(turn["event"], "edit");
    assert_eq!(w.read(MARKER), "personal notes");
    std::fs::write(turn["staged"].as_str().unwrap(), "edited").unwrap();
    send(&mut human, "closed");
    assert_eq!(finish(human).ok()["output"]["published"], true);
    assert_eq!(w.read(MARKER), "personal notes");
}

#[test]
fn only_the_active_writer_is_visible_and_its_failure_clears_the_marker() {
    let w = Work::new();
    let series = w.file("Lead_991201_0900.xlsm", "base");
    let path = series.to_str().unwrap();
    let marker = "Lead_991201_0901 [편집중 - Claude, xlsm].txt";
    let writer = spawn(
        &["--series", path, "--holder", "Claude Code private label"],
        &[&format!("touch={}", w.arg("ready")), &format!("wait-for={}", w.arg("release")), "exit=1"],
    );
    wait_for("writer", || w.path("ready").exists());
    let mut human = launch(path);
    assert_eq!(event(&mut human)["event"], "busy");
    assert_eq!(w.files(), ["Lead_991201_0900.xlsm", marker, "ready"]);
    assert!(!w.read(marker).contains("private"));
    assert!(!w.read(marker).contains(EDIT));
    send(&mut human, "cancel");
    finish(human).ok();
    assert!(w.path(marker).exists());
    w.file("release", "");
    finish(writer).error("child_failed");
    assert!(!w.path(marker).exists());
}
