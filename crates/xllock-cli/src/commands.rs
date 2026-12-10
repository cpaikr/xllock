//! Each command, and how the rule crate's results and errors become the
//! process contract's JSON.

use std::os::windows::io::AsRawHandle as _;
use std::path::Path;
use std::process::{Command as Process, Stdio};
use std::time::Duration;

use serde_json::{Value, json};
use xllock::Error;
use xllock::error::{ChildFailure, NoSeriesReason};
use xllock::run::{Finished, Publication, Request};
use xllock::series::SeriesRef;
use xllock::status::{LockState, Status};

use crate::cli::{Command, RunArgs};
use crate::envelope::{Failure, Warning};

pub struct Output {
    pub result: Value,
    pub warnings: Vec<Warning>,
}

pub fn run(command: Command) -> Result<Output, Failure> {
    match command {
        Command::Run(args) => run_child(args),
        Command::Status(args) => xllock::status::status(&args.series).map(status_json).map_err(|e| failure(&e)),
    }
}

fn path(p: &Path) -> String {
    p.display().to_string()
}

fn series_json(s: &SeriesRef) -> Value {
    json!({"folder": path(s.dir()), "name": s.name(), "extension": s.extension()})
}

fn millis(d: Duration) -> u64 {
    u64::try_from(d.as_millis()).unwrap_or(u64::MAX)
}

/// Joins a kill-on-close Job Object for the rest of xllock's life, so the
/// child and everything it starts are in the job from their first
/// instruction and die with xllock.
fn join_kill_on_close_job() -> Result<&'static win32job::Job, Failure> {
    let fail = |e: win32job::JobError| {
        Failure::new("io_error", format!("could not put xllock in a kill-on-close job: {e}"), None, json!({}), false)
    };
    let mut info = win32job::ExtendedLimitInfo::new();
    info.limit_kill_on_job_close();
    let job = win32job::Job::create_with_limit_info(&info).map_err(fail)?;
    job.assign_current_process().map_err(fail)?;
    // Closing the job's only handle kills every process in it, xllock
    // included, so it is never closed here; Windows closes it when the
    // process exits, after the exit status is set.
    Ok(Box::leak(Box::new(job)))
}

/// How long to wait for the descendants a finished child left running to
/// die before checking and publishing anyway.
const DESCENDANTS_GONE: Duration = Duration::from_secs(5);

/// Runs the child to its exit, then kills any descendant it left running, so
/// nothing writes to the staged output or the base while xllock checks and
/// publishes. The child is put in a kill-on-close job of its own right after
/// it starts; a descendant it starts before that is still in xllock's job
/// (`outer`) and dies when xllock exits.
fn run_contained(command: &mut Process, outer: &win32job::Job, files: [&Path; 2]) -> std::io::Result<i32> {
    let mut info = win32job::ExtendedLimitInfo::new();
    info.limit_kill_on_job_close();
    let job = win32job::Job::create_with_limit_info(&info).map_err(std::io::Error::other)?;
    let mut child = command.spawn()?;
    if let Err(e) = job.assign_process(child.as_raw_handle() as isize) {
        let _ = child.kill();
        let _ = child.wait();
        return Err(std::io::Error::other(format!("could not contain the command in a job: {e}")));
    }
    let status = child.wait();
    let left = job.query_process_id_list().unwrap_or_default();
    // Closing the job kills whatever the child left running, but not at
    // once: a killed process leaves the job before its handles are closed.
    // So wait until those processes have left xllock's own job and no
    // longer hold the staged output or the base.
    drop(job);
    let deadline = std::time::Instant::now() + DESCENDANTS_GONE;
    let still_there = || {
        outer.query_process_id_list().is_ok_and(|now| now.iter().any(|pid| left.contains(pid)))
            || files.iter().any(|f| xllock::probe::open_elsewhere(f).unwrap_or(false))
    };
    while !left.is_empty() && std::time::Instant::now() < deadline && still_there() {
        std::thread::sleep(Duration::from_millis(10));
    }
    status.map(|s| s.code().expect("a Windows process always has an exit code"))
}

fn run_child(args: RunArgs) -> Result<Output, Failure> {
    let outer = join_kill_on_close_job()?;
    let request = Request {
        series: args.series,
        expect_base: args.expect_base,
        base: args.base,
        wait: Duration::from_secs(args.wait),
        holder: args.holder,
    };
    let prepared = xllock::run::begin(request).map_err(|e| failure(&e))?;
    let (program, rest) = args.command.split_first().expect("clap requires a command");
    // The child's stdout joins its stderr on xllock's stderr, so stdout
    // stays one JSON document.
    let mut command = Process::new(program);
    command
        .args(rest)
        .env("XLLOCK_BASE", prepared.base_path())
        .env("XLLOCK_OUTPUT", prepared.staged_path())
        .env("XLLOCK_SERIES_DIR", prepared.series().dir())
        .stdin(Stdio::inherit())
        .stdout(Stdio::from(std::io::stderr()))
        .stderr(Stdio::from(std::io::stderr()));
    let exit = run_contained(&mut command, outer, [prepared.staged_path(), &prepared.base_path()]);
    let finished = prepared.finish(exit).map_err(|e| failure(&e))?;
    Ok(run_json(finished))
}

fn run_json(f: Finished) -> Output {
    let (published, sha256) = match f.publication {
        Publication::Published { digest } => (true, json!(digest)),
        Publication::NoOutput => (false, Value::Null),
    };
    let r = &f.record;
    let result = json!({
        "series": series_json(&f.series),
        "runId": r.run_id,
        "holder": r.label,
        "base": {"file": r.base, "path": path(&f.series.dir().join(&r.base)), "sha256": f.base_digest},
        "output": {
            "file": r.output,
            "path": path(&f.series.dir().join(&r.output)),
            "published": published,
            "sha256": sha256,
        },
        "child": {"exitCode": 0},
        "waitedMs": millis(f.waited),
    });
    Output { result, warnings: f.notices.into_iter().map(Warning::from).collect() }
}

fn status_json(s: Status) -> Output {
    let lock = match &s.lock {
        LockState::Free => json!({"held": false}),
        LockState::Held { holder } => json!({"held": true, "holder": holder}),
    };
    let newest = s.newest().file.clone();
    let ambiguous = if s.duplicates_of_newest.is_empty() {
        Value::Null
    } else {
        json!({"newest": newest, "duplicates": s.duplicates_of_newest})
    };
    let result = json!({
        "series": series_json(&s.series),
        "members": s.members.iter().map(|m| json!({"file": m.file, "stamp": m.stamp.to_string()})).collect::<Vec<_>>(),
        "base": newest,
        "lock": lock,
        "openElsewhere": s.open.iter().map(|m| json!({"file": m.file, "owner": m.owner})).collect::<Vec<_>>(),
        "ambiguousLatest": ambiguous,
        "staged": s.staged.iter().map(|p| path(p)).collect::<Vec<_>>(),
        "ledger": s.ledger,
    });
    Output { result, warnings: s.notices.into_iter().map(Warning::from).collect() }
}

fn opt_path(p: Option<&Path>) -> Value {
    p.map_or(Value::Null, |p| json!(path(p)))
}

/// A rule-crate error as a contract failure, with what the caller needs in
/// `error.details`.
fn failure(e: &Error) -> Failure {
    let details = match e {
        Error::Locked { waited, holder } => json!({"waitedMs": millis(*waited), "holder": holder}),
        Error::BaseMoved { expected, base } => json!({"expected": expected, "base": base}),
        Error::OpenElsewhere { open } => {
            json!({"open": open.iter().map(|m| json!({"file": m.file, "owner": m.owner})).collect::<Vec<_>>()})
        }
        Error::AmbiguousLatest { newest, duplicates } => json!({"newest": newest, "duplicates": duplicates}),
        Error::NoSeries { path: p, reason } => {
            let reason = match reason {
                NoSeriesReason::NotStamped => "not_stamped",
                NoSeriesReason::NoMembers => "no_members",
                NoSeriesReason::NoLaterStamp => "no_later_stamp",
            };
            json!({"path": path(p), "reason": reason})
        }
        Error::ChildFailed { child, staged, base_changed } => {
            let exit_code = match child {
                ChildFailure::Exited { code } => json!(code),
                ChildFailure::NotStarted { .. } => Value::Null,
            };
            json!({"exitCode": exit_code, "staged": opt_path(staged.as_deref()), "baseChanged": base_changed})
        }
        Error::BaseModified { base, before, after, staged } => json!({
            "base": base,
            "sha256Before": before,
            "sha256After": after,
            "staged": opt_path(staged.as_deref()),
        }),
        Error::PublishFailed { staged, output, .. } => json!({"staged": path(staged), "output": path(output)}),
        Error::InvalidBase { base } => json!({"base": base}),
        Error::Io { path: p, .. } => json!({"path": path(p)}),
    };
    let usage = matches!(e, Error::InvalidBase { .. });
    Failure::new(e.code().as_str(), e.message(), e.hint().map(str::to_owned), details, usage)
}
