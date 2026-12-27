//! Each command, and how the rule crate's results and errors become the
//! process contract's JSON.

use std::os::windows::io::AsRawHandle as _;
use std::path::{Path, PathBuf};
use std::process::{Command as Process, Stdio};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use xllock::Error;
use xllock::audit::{Audit, Limits};
use xllock::error::{ChildFailure, NoSeriesReason, PublishBlock};
use xllock::run::{ChildEnd, Finished, Publication, Request};
use xllock::series::SeriesRef;
use xllock::status::{LockState, Status};

use crate::cli::{Command, RunArgs, SeriesCommand};
use crate::envelope::{Failure, Warning};
use xllock::series::rules::{self, Decision};

pub struct Output {
    pub result: Value,
    pub warnings: Vec<Warning>,
}

/// Runs a JSON command. `started` is when xllock started, which the
/// ledger's timings count from.
pub fn run(command: Command, started: Instant) -> Result<Output, Failure> {
    match command {
        Command::Run(args) => run_child(args, started),
        Command::Manual(args) => crate::manual::run(&args.series),
        Command::Series(action) => {
            let report = match action {
                SeriesCommand::Show(args) => rules::show(&args.series),
                SeriesCommand::Split { args, .. } => rules::decide(&args.series, Decision::Split, args.expect_revision),
                SeriesCommand::Join(args) => rules::decide(&args.series, Decision::Join, args.expect_revision),
            }
            .map_err(|e| failure(&e))?;
            Ok(Output { result: json!(report), warnings: vec![] })
        }
        Command::Status(args) => xllock::status::status(&args.series).map(status_json).map_err(|e| failure(&e)),
        Command::Activity(args) => {
            xllock::activity::snapshot(&args.series).as_ref().map(activity_json).map_err(failure)
        }
        Command::Wait(args) => {
            let message = edit_message(&args.message, "wait")?;
            let (base, notices) = xllock::activity::wait(
                &args.series,
                Duration::from_secs(args.timeout),
                args.holder.as_deref(),
                &message,
            )
            .map_err(|e| failure(&e))?;
            Ok(Output {
                result: json!({"base": base, "waitedMs": millis(started.elapsed())}),
                warnings: notices.into_iter().map(Warning::from).collect(),
            })
        }
        Command::Audit(args) => {
            let root = args.root.unwrap_or_else(|| PathBuf::from("."));
            let limits = Limits { max_depth: args.max_depth, deadline: None };
            xllock::audit::audit(&root, limits).map(|a| audit_json(a, args.max_depth)).map_err(|e| failure(&e))
        }
        Command::Upgrade(args) => crate::upgrade::run(args.check),
        Command::Cleanup { args, apply } => {
            let root = args.root.unwrap_or_else(|| PathBuf::from("."));
            let mut report = xllock::cleanup::inspect(&root, apply, args.max_depth).map_err(|e| failure(&e))?;
            let mut warnings: Vec<_> = report.warnings.drain(..).map(Warning::from).collect();
            warnings.extend(walk_warning(&report.issues));
            Ok(Output { result: json!(report), warnings })
        }
        Command::Hook => unreachable!("main runs hook outside the JSON contract"),
    }
}

fn path(p: &Path) -> String {
    p.display().to_string()
}

fn series_json(s: &SeriesRef) -> Value {
    let mut value = json!({"folder": path(s.dir()), "name": s.name(), "extension": s.extension()});
    if let Some(suffix) = s.split_suffix() {
        value["suffix"] = json!(suffix);
    }
    value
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

/// How long to wait, after the child exits, for the processes it started
/// to die and let go of the staged output and the base.
const DESCENDANTS_GONE: Duration = Duration::from_secs(5);

/// Set only by the process tests: do not put the child in a job of its own,
/// as if it had started a helper before it could be put there.
const TEST_SKIP_CHILD_JOB: &str = "XLLOCK_TEST_SKIP_CHILD_JOB";

/// Runs the child to its exit and returns once nothing it started is still
/// running, or with the pids of what still is after [`DESCENDANTS_GONE`].
///
/// Right after it starts, the child is put in a kill-on-close job of its
/// own, closed when it exits, which kills promptly whatever it left running.
/// A helper it started before that assignment is only in xllock's job
/// (`outer`). Either way, publishing waits until `outer` holds no process
/// but xllock itself, checked rather than assumed. Killing is asynchronous
/// and a killed process leaves its job before its handles close, so the
/// wait also covers `files` (the staged output and the base) being held.
fn run_contained(command: &mut Process, outer: &win32job::Job, files: [&Path; 2]) -> ChildEnd {
    let spawned = Instant::now();
    let not_started = |exit| ChildEnd { exit: Err(exit), child: spawned.elapsed(), still_running: Vec::new() };
    let mut info = win32job::ExtendedLimitInfo::new();
    info.limit_kill_on_job_close();
    let job = match win32job::Job::create_with_limit_info(&info) {
        Ok(job) => job,
        Err(e) => return not_started(std::io::Error::other(e)),
    };
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(e) => return not_started(e),
    };
    if std::env::var_os(TEST_SKIP_CHILD_JOB).is_none()
        && let Err(e) = job.assign_process(child.as_raw_handle() as isize)
    {
        let _ = child.kill();
        let _ = child.wait();
        return not_started(std::io::Error::other(format!("could not contain the command in a job: {e}")));
    }
    let exit = child.wait().map(|s| s.code().expect("a Windows process always has an exit code"));
    let child_time = spawned.elapsed();
    // Whether closing the job has anything to kill; an error counts as yes.
    let left_running = job.query_process_id_list().map_or(true, |pids| !pids.is_empty());
    drop(job);

    let me = std::process::id();
    let survivors = || -> Vec<u32> {
        // A job that cannot be queried is treated as holding an unknown
        // process: publishing waits and then refuses rather than assume.
        outer.query_process_id_list().map_or_else(
            |_| vec![0],
            |pids| pids.into_iter().filter_map(|p| u32::try_from(p).ok()).filter(|p| *p != me).collect(),
        )
    };
    let deadline = std::time::Instant::now() + DESCENDANTS_GONE;
    let mut waited_for_any = left_running;
    loop {
        let still_running = survivors();
        // Files are waited on only after something had to be killed, so a
        // person opening the base does not delay every run.
        waited_for_any |= !still_running.is_empty();
        let held = waited_for_any && files.iter().any(|f| xllock::probe::open_elsewhere(f).unwrap_or(false));
        if (still_running.is_empty() && !held) || std::time::Instant::now() >= deadline {
            return ChildEnd { exit, child: child_time, still_running };
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn edit_message(text: &str, command: &str) -> Result<xllock::run::EditMessage, Failure> {
    text.parse().map_err(|reason| {
        Failure::usage(format!("invalid --message: {reason}"), format!("run `xllock {command} --help` for options"))
    })
}

fn run_child(args: RunArgs, started: Instant) -> Result<Output, Failure> {
    let message = edit_message(&args.message, "run")?;
    let outer = join_kill_on_close_job()?;
    let request = Request {
        series: args.series,
        expect_base: args.expect_base,
        expect_digest: args.expect_base_sha256,
        base: args.base,
        resolves: args.resolves,
        wait: Duration::from_secs(args.wait),
        holder: args.holder,
        message,
        started,
    };
    let prepared = xllock::run::begin(&request).map_err(|e| failure(&e))?;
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
    let folder = finished.series.dir().to_owned();
    let mut output = run_json(finished);
    maintain(&folder, &mut output);
    Ok(output)
}

pub(crate) fn maintain(folder: &Path, output: &mut Output) {
    let (summary, notice, expiry) = xllock::cleanup::maintain(folder);
    output.result["staging"] = json!(summary);
    output.warnings.extend(expiry.into_iter().map(Warning::from));
    output.warnings.extend(notice.map(Warning::from));
}

pub(crate) fn run_json(f: Finished) -> Output {
    let (published, sha256) = match f.publication {
        Publication::Published { digest } => (true, json!(digest)),
        Publication::NoOutput => (false, Value::Null),
    };
    let r = &f.record;
    let result = json!({
        "series": series_json(&f.series),
        "runId": r.run_id,
        "holder": r.label,
        "message": r.message,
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

fn lock_json(lock: &LockState) -> Value {
    match lock {
        LockState::Free => json!({"held": false}),
        LockState::Held { holder } => json!({"held": true, "holder": holder}),
    }
}

fn activity_json(s: &xllock::activity::Snapshot) -> Output {
    Output {
        result: json!({
            "series": series_json(&s.series),
            "base": s.base,
            "stagingDir": s.series.staging_dir(),
            "manualRequested": s.manual_requested,
            "lock": lock_json(&s.lock),
            "waiters": s.waiters
        }),
        warnings: vec![],
    }
}

fn status_json(s: Status) -> Output {
    let staging = xllock::cleanup::summary(&s.staged);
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
        "baseSha256": s.base_digest,
        "manualRequested": s.manual_requested,
        "lock": lock_json(&s.lock),
        "waiters": xllock::activity::waiters(&s.series),
        "openElsewhere": s.open.iter().map(|m| json!({"file": m.file, "owner": m.owner})).collect::<Vec<_>>(),
        "ambiguousLatest": ambiguous,
        "staged": s.staged.iter().map(|p| path(p)).collect::<Vec<_>>(),
        "staging": staging,
        "unpublishedEdits": s.unpublished,
        "ledger": s.ledger,
    });
    Output { result, warnings: s.notices.into_iter().map(Warning::from).collect() }
}

fn walk_warning(issues: &[String]) -> Option<Warning> {
    (!issues.is_empty()).then(|| Warning { code: "walk_incomplete", message: issues.join(" "), expiry: None })
}

fn audit_json(a: Audit, max_depth: usize) -> Output {
    let series: Vec<Value> = a
        .series
        .into_iter()
        .map(|m| {
            let mut row = json!({
                "folder": path(&m.folder),
                "name": m.name,
                "extension": m.extension,
                "lastPublished": m.last_published,
                "unrecorded": m.unrecorded,
            });
            if let Some(suffix) = m.suffix {
                row["suffix"] = json!(suffix);
            }
            row
        })
        .collect();
    let warnings = walk_warning(&a.walk.scan_issues(max_depth)).into_iter().collect();
    Output { result: json!({"root": path(&a.root), "series": series}), warnings }
}

fn opt_path(p: Option<&Path>) -> Value {
    p.map_or(Value::Null, |p| json!(path(p)))
}

/// A rule-crate error as a contract failure, with what the caller needs in
/// `error.details`.
pub(crate) fn failure(e: &Error) -> Failure {
    let details = match e {
        Error::Locked { waited, holder, .. } => json!({"waitedMs": millis(*waited), "holder": holder}),
        Error::BaseMoved { expected, base, publications, changed_bytes } => {
            let mut details = json!({"expected": expected, "base": base, "publications": publications});
            if *changed_bytes {
                details["bytesChanged"] = json!(true);
            }
            details
        }
        Error::OpenElsewhere { open } => {
            json!({"open": open.iter().map(|m| json!({"file": m.file, "owner": m.owner})).collect::<Vec<_>>()})
        }
        Error::SeriesAmbiguous { members } => json!({"members": members}),
        Error::SeriesChanged => json!({}),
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
        Error::PublishFailed { staged, output, cause } => {
            let still_running = match cause {
                PublishBlock::StillRunning { pids } => json!(pids),
                PublishBlock::Io(_) | PublishBlock::Conflict(_) => json!([]),
            };
            let mut details = json!({"staged": path(staged), "output": path(output), "stillRunning": still_running});
            if let PublishBlock::Conflict(reason) = cause {
                details["conflict"] = json!(reason);
            }
            details
        }
        Error::ReservedName { name } => json!({"name": name}),
        Error::InvalidBase { base } => json!({"base": base}),
        Error::InvalidResolves { run_id } => json!({"resolves": run_id}),
        Error::InvalidRoot { root } => json!({"root": path(root)}),
        Error::Io { path: p, .. } => json!({"path": path(p)}),
    };
    let usage = e.code() == xllock::ErrorCode::InvalidInvocation;
    Failure::new(e.code().as_str(), e.message(), e.hint().map(Into::into), details, usage)
}
