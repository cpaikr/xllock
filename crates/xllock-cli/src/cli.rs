//! The command model. Help text here is the CLI's only command inventory.

use std::path::PathBuf;

use clap::{Args, Parser, Subcommand};

const ROOT_AFTER: &str = "\
A series is every file in one folder whose names differ only by a
_YYMMDD_HHMM stamp before the extension (.xlsx, .xlsm, .xlsb), such as
Lead_261210_1600.xlsx and Lead_261210_2042.xlsx. Name it by any version.

Typical flow:
  1. xllock status --series Lead_261210_1600.xlsx
  2. xllock run --series Lead_261210_1600.xlsx --expect-base Lead_261210_1600.xlsx -- <command> [args...]

Output:
  Commands print one JSON object to stdout: {ok, command, result, warnings,
  error, metadata}. Exit status 0 = ok, 1 = failure, 2 = invalid invocation.
  error.code is stable: locked, base_moved, open_elsewhere, ambiguous_latest,
  no_series, child_failed, base_modified, publish_failed, invalid_invocation,
  io_error, internal_error. --pretty indents JSON. Help and --version are
  plain text.

xllock never starts Excel and never parses, modifies, or deletes a workbook.";

const RUN_AFTER: &str = "\
In order: take the series lock (waiting up to --wait), pick the newest
version as the base, refuse if it is not --expect-base, refuse while any
version is open for editing in another program, refuse if the newest is a
byte-identical copy of an older one, then run the command with:

  XLLOCK_BASE        the base to read; it must not be changed
  XLLOCK_OUTPUT      where to save the next version (a staging folder)
  XLLOCK_SERIES_DIR  the series folder

The command's stdout and stderr go to xllock's stderr. When it exits zero,
the base is unchanged, and it saved XLLOCK_OUTPUT, xllock moves the file into
the series under the next version's name, never over an existing file.
Otherwise nothing is published and a saved file stays in staging. The
command and everything it starts are killed if xllock is killed.";

#[derive(Debug, Parser)]
#[command(
    name = "xllock",
    bin_name = "xllock",
    version,
    about = "Let one writer at a time save the next version of a timestamp-versioned workbook.",
    after_help = ROOT_AFTER
)]
pub struct Cli {
    /// Indent JSON output.
    #[arg(long, global = true)]
    pub pretty: bool,

    #[command(subcommand)]
    pub command: Command,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// Run a command that saves the next version, holding the series lock.
    #[command(after_help = RUN_AFTER)]
    Run(RunArgs),
    /// Report the series: versions, holder, open files, leftovers, ledger.
    Status(StatusArgs),
}

impl Command {
    pub const fn name(&self) -> &'static str {
        match self {
            Self::Run(_) => "run",
            Self::Status(_) => "status",
        }
    }
}

#[derive(Debug, Args)]
pub struct RunArgs {
    /// Path of any version of the series.
    #[arg(long, value_name = "PATH")]
    pub series: PathBuf,

    /// The version the edit was planned against; fail with `base_moved` if
    /// the newest version is another.
    #[arg(long, value_name = "FILE")]
    pub expect_base: Option<String>,

    /// Seconds to wait for another holder before failing with locked.
    #[arg(long, value_name = "SECONDS", default_value_t = 10)]
    pub wait: u64,

    /// A label for who holds the lock, shown to others while it runs.
    #[arg(long, value_name = "LABEL")]
    pub holder: Option<String>,

    /// Use this version as the base instead of the newest, to settle
    /// `ambiguous_latest`.
    #[arg(long, value_name = "FILE")]
    pub base: Option<String>,

    /// The command to run, after `--`.
    #[arg(last = true, required = true, value_name = "COMMAND")]
    pub command: Vec<String>,
}

#[derive(Debug, Args)]
pub struct StatusArgs {
    /// Path of any version of the series.
    #[arg(long, value_name = "PATH")]
    pub series: PathBuf,
}
