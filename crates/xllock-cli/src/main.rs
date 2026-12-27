//! `xllock`: the process boundary. Parses arguments, runs one command, and
//! writes exactly one stdout document: a JSON envelope, or plain text for
//! help and `--version`. Only the child's output goes to stderr. `hook` is
//! the exception: it writes nothing to stdout and its report to stderr.

mod cli;
mod commands;
mod envelope;
mod hook;
mod manual;
mod release;
mod upgrade;

use std::io::Write as _;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::process::ExitCode;
use std::sync::{Mutex, Once};

use clap::Parser as _;
use clap::error::ErrorKind;

use crate::cli::{Cli, Command};
use crate::envelope::{Envelope, Failure};

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

fn write_stdout(text: &str) -> bool {
    let mut out = std::io::stdout().lock();
    // A closed pipe leaves nothing useful to report.
    out.write_all(text.as_bytes()).and_then(|()| out.flush()).is_ok()
}

fn command_name(argv: &[String]) -> String {
    argv.iter().skip(1).find(|a| !a.starts_with('-')).cloned().unwrap_or_default()
}

static PANIC: Mutex<Option<String>> = Mutex::new(None);

/// Replaces the default panic hook, which writes to stderr, so a panic's
/// message and location end up in the JSON document instead, or, for
/// `hook`, nowhere.
pub fn silence_panics() {
    static INSTALL: Once = Once::new();
    INSTALL.call_once(|| {
        std::panic::set_hook(Box::new(|info| {
            if let Ok(mut slot) = PANIC.lock() {
                *slot = Some(info.to_string());
            }
        }));
    });
}

/// Runs a command with a panic turned into an `internal_error` failure. A
/// panic unwinds through the rule crate's guards, so the holder record is
/// removed and the lock released before the document is written.
fn guarded<T>(run: impl FnOnce() -> Result<T, Failure>) -> Result<T, Failure> {
    silence_panics();
    catch_unwind(AssertUnwindSafe(run)).unwrap_or_else(|_| {
        let detail = PANIC.lock().ok().and_then(|mut slot| slot.take()).unwrap_or_default();
        Err(Failure::internal(&detail.split_whitespace().collect::<Vec<_>>().join(" ")))
    })
}

fn main() -> ExitCode {
    let started = std::time::Instant::now();
    let argv_os: Vec<std::ffi::OsString> = std::env::args_os().collect();
    let Some(argv) = argv_os.iter().map(|a| a.to_str().map(str::to_owned)).collect::<Option<Vec<String>>>() else {
        let failure =
            Failure::usage("arguments must be valid Unicode".to_owned(), "run `xllock --help` for commands".to_owned());
        write_stdout(&Envelope::failure("", &failure).render(false));
        return ExitCode::from(failure.exit_code());
    };
    // Only xllock's own arguments: the child's come after `--`.
    let pretty = argv.iter().take_while(|a| *a != "--").any(|a| a == "--pretty");
    // Bare `xllock` is exactly `xllock --help`.
    let parse_args = if argv.len() == 1 { vec![argv[0].clone(), "--help".to_owned()] } else { argv.clone() };
    let cli = match Cli::try_parse_from(&parse_args) {
        Ok(cli) => cli,
        Err(e) if matches!(e.kind(), ErrorKind::DisplayHelp | ErrorKind::DisplayVersion) => {
            write_stdout(&e.to_string());
            return ExitCode::SUCCESS;
        }
        // `hook` is outside the JSON contract and must never fail a
        // session: an argument it does not know is reported on stderr with
        // exit status 0.
        Err(e) if command_name(&argv) == "hook" => {
            let mut err = std::io::stderr().lock();
            let _ = writeln!(err, "xllock hook: {}", e.to_string().lines().next().unwrap_or("invalid arguments"));
            return ExitCode::SUCCESS;
        }
        Err(e) => {
            let rendered = e.to_string();
            // clap lists missing flags below the first line. Include them
            // so an outdated caller can see which argument it needs.
            let mut lines = rendered.lines();
            let mut message = lines.next().unwrap_or("invalid arguments").trim_start_matches("error: ").to_owned();
            if e.kind() == ErrorKind::MissingRequiredArgument {
                for arg in lines.take_while(|line| !line.trim().is_empty()) {
                    message.push(' ');
                    message.push_str(arg.trim());
                }
            }
            let command = command_name(&argv);
            let hint = if command.is_empty() || e.kind() == ErrorKind::InvalidSubcommand {
                "run `xllock --help` for commands".to_owned()
            } else {
                format!("run `xllock {command} --help` for options")
            };
            let failure = Failure::usage(message, hint);
            write_stdout(&Envelope::failure(&command, &failure).render(pretty));
            return ExitCode::from(failure.exit_code());
        }
    };
    if let Command::Hook = cli.command {
        return hook::run();
    }
    let name = cli.command.name();
    match guarded(|| commands::run(cli.command, started)) {
        Ok(output) => {
            let document = Envelope::success(name, output.result, &output.warnings).render(cli.pretty);
            // Older launchers silently ignore unknown warnings. Neither
            // those clients nor a broken pipe can start the countdown.
            if write_stdout(&document)
                && (name != "manual" || std::env::var("XLLOCK_EXPLORER_EXPIRY").as_deref() == Ok("1"))
            {
                for warning in output.warnings.iter().filter_map(|w| w.expiry.as_ref()) {
                    warning.delivered();
                }
            }
            ExitCode::SUCCESS
        }
        Err(failure) => {
            write_stdout(&Envelope::failure(name, &failure).render(cli.pretty));
            ExitCode::from(failure.exit_code())
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_panic_becomes_an_internal_error() {
        let failure = super::guarded::<()>(|| panic!("boom")).expect_err("a failure");
        assert_eq!((failure.code, failure.exit_code()), ("internal_error", 1));
        assert!(failure.message.contains("boom") && failure.message.contains("main.rs"), "{}", failure.message);
    }
}
