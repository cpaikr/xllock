//! Launcher protocol. Events go to stderr, one final envelope to stdout.
//! stdin belongs only to the launcher. EOF at any phase abandons the
//! request without moving anything, even if a working copy exists.

use std::io::{BufRead as _, Write as _};
use std::path::Path;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use xllock::Error;
use xllock::run::{ChildEnd, Manual};

use crate::commands::{Output, failure, run_json};
use crate::envelope::Failure;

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
    let started = Instant::now();
    event(&json!({
        "event":"edit", "base":prepared.base_path(), "sha256":prepared.base_digest(),
        "staged":prepared.staged_path(), "output":prepared.output_path()
    }))?;
    if rx.recv().as_deref() != Ok("closed") {
        return Ok(cancelled());
    }
    let end = ChildEnd { exit: Ok(0), child: started.elapsed(), still_running: vec![] };
    prepared.finish(end).map(run_json).map_err(|e| failure(&e))
}
