//! Launcher protocol. Events go to stderr, one final envelope to stdout.
//! stdin belongs only to the launcher. EOF at any phase abandons the
//! request without moving anything, even if a working copy exists.

use std::io::{BufRead as _, Write as _};
use std::path::Path;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use xllock::Error;
use xllock::run::{ChildEnd, Manual, Prepared, Publication};

use crate::commands::{Output, failure, run_json};
use crate::envelope::{Failure, Warning};

fn event(value: &Value) -> Result<(), Failure> {
    writeln!(std::io::stderr().lock(), "{value}")
        .map_err(|_| Failure::new("io_error", "launcher disconnected".into(), None, json!({}), false))
}

fn cancelled() -> Output {
    Output { result: json!({"state":"cancelled"}), warnings: vec![] }
}

fn read_only(path: &Path) -> Result<Output, Failure> {
    let status = xllock::status::status(path).map_err(|e| failure(&e))?;
    let newest = &status.newest().file;
    if !status.duplicates_of_newest.is_empty() {
        return Err(failure(&Error::AmbiguousLatest {
            newest: newest.clone(),
            duplicates: status.duplicates_of_newest,
        }));
    }
    let base = status.series.dir().join(newest);
    if status.base_digest.is_none() {
        return Err(failure(&Error::OpenElsewhere { open: status.open }));
    }
    Ok(Output { result: json!({"state":"read","path":base}), warnings: vec![] })
}

pub fn run(path: &Path) -> Result<Output, Failure> {
    let request = Manual::reserve(path).map_err(|e| failure(&e))?;
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        // .NET Framework can prefix redirected stdin with a UTF-8 BOM
        // when the inherited console uses code page 65001.
        for (index, mut line) in std::io::stdin().lock().lines().map_while(Result::ok).enumerate() {
            if index == 0 && line.starts_with('\u{feff}') {
                line.remove(0);
            }
            if tx.send(line).is_err() {
                break;
            }
        }
    });
    let mut waiting = false;
    let prepared = loop {
        let busy = match request.try_begin() {
            Ok(prepared) => break prepared,
            Err(Error::Locked { holder, .. }) => json!({"event":"busy","holder":holder}),
            Err(Error::OpenElsewhere { open }) => json!({"event":"busy","open":open[0].file}),
            Err(e) => return Err(failure(&e)),
        };
        if !waiting {
            event(&busy)?;
            match rx.recv().as_deref() {
                Ok("read") => {
                    drop(request);
                    return read_only(path);
                }
                Ok("wait") => waiting = true,
                _ => return Ok(cancelled()),
            }
        }
        // Sleep in the channel so cancelling a queued request is immediate.
        // Avoid repeated refusals and holder writes while an external file
        // stays open. Always redo the complete check under the writer lock.
        loop {
            if !matches!(rx.recv_timeout(Duration::from_millis(250)), Err(RecvTimeoutError::Timeout)) {
                return Ok(cancelled());
            }
            if !busy["open"]
                .as_str()
                .is_some_and(|name| xllock::probe::open_elsewhere(&path.with_file_name(name)).unwrap_or(false))
            {
                break;
            }
        }
    };
    edit(prepared, &rx, request)
}

/// The edit turn: the launcher reports `checkpoint` any number of times,
/// then `closed`. Both locks stay held from the `edit` event until this
/// returns, so no other writer starts between a checkpoint and further
/// editing. Anything else publishes nothing more; checkpoints already
/// published stay. `cancel` means the launcher knows nothing is left to
/// publish. A lost pipe does not, so a changed working copy is recorded.
fn edit(mut prepared: Prepared, rx: &mpsc::Receiver<String>, reservation: Manual) -> Result<Output, Failure> {
    let folder = prepared.series().dir().to_owned();
    let mut started = Instant::now();
    let mut published = Vec::new();
    let next = prepared.prepare_checkpoint().map_err(|e| failure(&e))?;
    event(&json!({
        "event":"edit", "cleanup":true, "base":prepared.base_path(), "sha256":prepared.base_digest(),
        "staged":prepared.staged_path(), "output":prepared.output_path(), "checkpoint":next
    }))?;
    loop {
        match rx.recv().as_deref() {
            Ok("closed") => break,
            Ok("checkpoint") => {
                let since = started.elapsed();
                let mut reply = match prepared.checkpoint(since) {
                    Ok(done) => {
                        let output = match done.publication {
                            Publication::Published { digest } => {
                                published.push(json!(prepared.base_path()));
                                started = Instant::now();
                                json!({"file": prepared.record().base, "path": prepared.base_path(), "sha256": digest})
                            }
                            Publication::NoOutput => Value::Null,
                        };
                        let warnings: Vec<Warning> = done.notices.into_iter().map(Warning::from).collect();
                        json!({"event":"checkpoint", "published": !output.is_null(), "output": output, "warnings": warnings})
                    }
                    Err(e) => {
                        let f = failure(&e);
                        json!({"event":"checkpoint", "published": false,
                               "error": {"code": f.code, "message": f.message, "details": f.details}})
                    }
                };
                // The base, its digest and the next copy's path, whether or
                // not this checkpoint moved them.
                reply["base"] = json!(prepared.base_path());
                reply["sha256"] = json!(prepared.base_digest());
                reply["nextOutput"] = json!(prepared.output_path());
                // A folder that cannot be made now must not end the edit
                // after a publication; the launcher makes it before copying.
                reply["checkpoint"] =
                    json!(prepared.prepare_checkpoint().unwrap_or_else(|_| prepared.checkpoint_path()));
                // A reply nobody reads means the launcher is gone.
                if event(&reply).is_err() {
                    return Ok(lost(prepared, started.elapsed(), &published));
                }
            }
            Ok("unchanged") => {
                remove_pending(&prepared);
                let mut output = cancelled_after(&published);
                output.warnings = prepared.unchanged(started.elapsed()).into_iter().map(Warning::from).collect();
                drop(reservation);
                crate::commands::maintain(&folder, &mut output);
                return Ok(output);
            }
            Ok("cancel") => {
                remove_pending(&prepared);
                if let Some(dir) = prepared.staged_path().parent() {
                    let _ = std::fs::remove_dir(dir);
                }
                return Ok(cancelled_after(&published));
            }
            _ => return Ok(lost(prepared, started.elapsed(), &published)),
        }
    }
    let end = ChildEnd { exit: Ok(0), child: started.elapsed(), still_running: vec![] };
    let mut output = prepared.finish(end).map(run_json).map_err(|e| failure(&e))?;
    drop(reservation);
    crate::commands::maintain(&folder, &mut output);
    output.result["checkpoints"] = json!(published);
    Ok(output)
}

/// Removes the folder for a checkpoint copy that was never made.
fn remove_pending(prepared: &Prepared) {
    if let Some(pending) = prepared.checkpoint_path().parent() {
        let _ = std::fs::remove_dir(pending);
    }
}

/// The launcher went away without saying how the edit ended.
fn lost(prepared: Prepared, edited: Duration, published: &[Value]) -> Output {
    remove_pending(&prepared);
    let mut output = cancelled_after(published);
    output.warnings = prepared.abandon(edited).into_iter().map(Warning::from).collect();
    output
}

fn cancelled_after(published: &[Value]) -> Output {
    let mut output = cancelled();
    output.result["checkpoints"] = json!(published);
    output
}
