//! The command model. Help text here is the CLI's only command inventory.

use std::path::PathBuf;

use clap::{Args, Parser, Subcommand};

const ROOT_AFTER: &str = "\
A series is every file in one folder whose names differ only by a
_YYMMDD_HHMM stamp before the extension (.xlsx, .xlsm, .xlsb), such as
Lead_261210_1600.xlsx and Lead_261210_2042.xlsx. Name it by any version.
When suffixes after the stamp differ, use xllock series show before editing.
Confirm the grouping with the user before series split or series join.

Typical flow:
  1. xllock status --series Lead_261210_1600.xlsx
  2. If busy, use xllock wait, then read status and the latest version again.
  3. xllock run --series Lead_261210_1600.xlsx --expect-base Lead_261210_1600.xlsx
       --expect-base-sha256 <baseSha256> --message \"Update WACC inputs\" -- <command> [args...]

Saved outside xllock: xllock audit lists them; xllock hook is the check for
a hook run after every shell command.

Update: xllock upgrade --check, then xllock upgrade.

Output:
  Commands except hook print one JSON object to stdout: {ok, command, result,
  warnings, error, metadata}. Exit status 0 = ok, 1 = failure, 2 = invalid
  invocation.
  error.code is stable: locked, base_moved, open_elsewhere, ambiguous_latest,
  series_ambiguous, series_changed, no_series, child_failed, base_modified, publish_failed, invalid_invocation,
  io_error, internal_error, and for upgrade the codes in xllock upgrade --help.
  --pretty indents JSON. Help and --version are plain text.

xllock never starts Excel, edits workbook contents or deletes a series member.
Staging drafts can expire after 14 days. See xllock cleanup --help.
Only xllock upgrade uses the network.";

const RUN_AFTER: &str = "\
Yield to pending manual edits on every lock attempt. Take the series lock
(waiting up to --wait), pick the newest
version as the base, refuse if it is not --expect-base, refuse while any
version is open for editing in another program, refuse if the newest is a
byte-identical copy of an older one, then run the command with:

  XLLOCK_BASE        the base to read; it must not be changed
  XLLOCK_OUTPUT      where to save the next version (a staging folder)
  XLLOCK_SERIES_DIR  the series folder

The command's stdout and stderr go to xllock's stderr. When it exits zero,
the base is unchanged, the series is still closed and unchanged, and the
command saved XLLOCK_OUTPUT, xllock moves the file into
the series under the next version's name, never over an existing file.
Failed saves in staging can expire after 14 days, even if unique.
Verified duplicates can be discarded immediately. See cleanup --help.
The command and everything it starts are killed if xllock is killed.";

const AUDIT_AFTER: &str = "\
Walks the folder (default: the current one) for managed series: those whose
folder has a ledger, .xllock/<series>.jsonl. For each it lists the versions
that sort after the ledger's last published output and that the ledger did
not publish: versions saved outside xllock. Names only; no workbook is opened.
A series whose ledger published nothing has none. The walk skips dot-folders
(but reads .xllock), node_modules, target, and AppData. It follows no links.
A walk_incomplete warning reports folders skipped due to depth or read errors.";

const HOOK_AFTER: &str = "\
For a hook that runs after every shell command, in any agent harness. Not
JSON. Checks the managed series under the current folder for versions saved
outside xllock (as xllock audit does) and reports each one once.

  Nothing new, or anything goes wrong: prints nothing, exit status 0.
  A version saved outside xllock that no earlier hook in this folder reported:
  one paragraph on stderr, exit status 2.

stdin is never read. The first hook in a folder remembers what is already
there without reporting it. A cache per folder, %TEMP%\\xllock\\hook-<hash>.json,
lists the series folders; it is rebuilt by a walk (at most 2 seconds, 12
folders deep) when older than 10 minutes, or XLLOCK_HOOK_TTL_SECONDS.";

const UPGRADE_AFTER: &str = "\
Manages only an installation made by the release installer, which writes
.xllock-receipt.json beside xllock.exe; the executable must still match it.
Reads the latest stable release of cpaikr/xllock on github.com. --check
fetches its release-manifest.json to report whether it is newer and has a
win32-x64 archive; it downloads no archive and changes nothing. Otherwise
xllock downloads the archive, checks it against release-manifest.json and
SHA256SUMS, checks that it holds one xllock.exe and one LICENSE.md (other
plain top-level files are ignored; directories, links, and other executables
are refused) and that the new xllock.exe reports the release version, then
replaces xllock.exe and its receipt. The replaced executable stays beside it
as .xllock-old-<pid>.exe until a later upgrade removes it. One upgrade runs
at a time per installation.

error.code: unmanaged_installation, upgrade_receipt_mismatch (reinstall with
the release installer), upgrade_locked, upgrade_source_unavailable (retry
later), upgrade_release_invalid, upgrade_verification_failed, upgrade_failed
(the installation is unchanged or restored), upgrade_recovery_required (see
error.hint), upgrade_unsupported.";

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
    /// Reserve a manual edit for the Explorer launcher over private pipes.
    /// Waits for launcher input. Does not start Excel. Use the Explorer
    /// menu for interactive editing.
    Manual(ManualArgs),
    /// Inspect or confirm how suffixes after the timestamp define versions.
    #[command(subcommand)]
    Series(SeriesCommand),
    /// Report the series: versions, holder, open files, leftovers, ledger.
    Status(StatusArgs),
    /// Show the current holder, waiters and newest name without opening workbooks.
    Activity(StatusArgs),
    /// Wait for the writer and any Explorer request to finish. Return the
    /// latest name without reserving a turn. Recheck status and read the
    /// latest workbook before planning. Timeout returns locked.
    Wait(WaitArgs),
    /// List the managed series under a folder and versions saved outside
    /// xllock.
    #[command(after_help = AUDIT_AFTER)]
    Audit(AuditArgs),
    /// Preview staging under a folder. Only --apply changes files during this command.
    #[command(after_help = "Successful edits also check staging in the workbook folder.
Verified duplicates can be removed immediately. Inactive drafts, even
unique ones, can expire 14 days after creation, last write or recorded
finish, whichever is latest. The first maintenance or --apply in a folder
starts a 14-day grace period for age-based removal. Unresolved Explorer
edits also get at least seven days after an expiration warning.
Copy needed drafts outside .xllock. Published versions never expire.")]
    Cleanup {
        #[command(flatten)]
        args: AuditArgs,
        /// Recheck the tree and permanently remove verified duplicates and expired drafts.
        #[arg(long)]
        apply: bool,
    },
    /// For a post-command hook: report new versions saved outside xllock
    /// under the current folder, on stderr. Not JSON.
    #[command(after_help = HOOK_AFTER)]
    Hook,
    /// Replace this installation with the latest release, or check for one.
    #[command(after_help = UPGRADE_AFTER)]
    Upgrade(UpgradeArgs),
}

impl Command {
    pub const fn name(&self) -> &'static str {
        match self {
            Self::Run(_) => "run",
            Self::Manual(_) => "manual",
            Self::Series(_) => "series",
            Self::Status(_) => "status",
            Self::Wait(_) => "wait",
            Self::Activity(_) => "activity",
            Self::Audit(_) => "audit",
            Self::Cleanup { .. } => "cleanup",
            Self::Hook => "hook",
            Self::Upgrade(_) => "upgrade",
        }
    }
}

#[derive(Debug, Args)]
pub struct ManualArgs {
    #[arg(long, value_name = "PATH")]
    pub series: PathBuf,
    /// Launcher handshake. Earlier CLIs reject this flag before admission.
    #[arg(long, hide = true)]
    pub require_series_rules: bool,
    /// Launcher handshake for the `checkpoint` request. Earlier CLIs
    /// reject this flag before admission.
    #[arg(long, hide = true)]
    pub checkpoints: bool,
}

#[derive(Debug, Subcommand)]
pub enum SeriesCommand {
    /// List all candidate filenames and the saved rule without opening workbooks.
    Show(StatusArgs),
    /// Treat each suffix, including no suffix, as an independent series.
    Split {
        #[arg(long, value_parser = ["suffix"])]
        by: String,
        #[command(flatten)]
        args: DecisionArgs,
    },
    /// Treat the currently visible suffixes as versions of the same file.
    Join(DecisionArgs),
}

#[derive(Debug, Args)]
pub struct DecisionArgs {
    /// An existing version. Applies to this folder, name and extension.
    #[arg(long, value_name = "PATH")]
    pub series: PathBuf,
    /// Refuse if the rule or file list changed since series show.
    #[arg(long, value_name = "HEX")]
    pub expect_revision: Option<xllock::Digest>,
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

    /// SHA-256 of the bytes you read (status baseSha256). Also detects
    /// same-name saves. On `base_moved`, reread and replan before retrying.
    #[arg(long, requires = "expect_base", value_name = "HEX")]
    pub expect_base_sha256: Option<xllock::Digest>,

    /// Seconds to wait for another holder before failing with locked.
    #[arg(long, value_name = "SECONDS", default_value_t = 10)]
    pub wait: u64,

    /// A label for who holds the lock, shown to others while it runs.
    #[arg(long, value_name = "LABEL")]
    pub holder: Option<String>,

    /// Describe the intended edit in one line. Other sessions see it and
    /// the ledger retains it. Omit client names and sensitive figures.
    #[arg(long, value_name = "TEXT")]
    pub message: String,

    /// Use this version as the base instead of the newest, to settle
    /// `ambiguous_latest` or to redo a write saved outside xllock.
    #[arg(long, value_name = "FILE")]
    pub base: Option<String>,

    /// The run id of an unpublished edit (status `unpublishedEdits`) that
    /// this write includes or the person declined. Repeatable. Stops the
    /// warning about it once this run succeeds.
    #[arg(long, value_name = "RUN_ID")]
    pub resolves: Vec<String>,

    /// The command to run, after `--`.
    #[arg(last = true, required = true, value_name = "COMMAND")]
    pub command: Vec<String>,
}

#[derive(Debug, Args)]
pub struct WaitArgs {
    /// Path of any version of the series.
    #[arg(long, value_name = "PATH")]
    pub series: PathBuf,
    /// Seconds before returning locked. Zero checks once.
    #[arg(long, value_name = "SECONDS", default_value_t = 3600)]
    pub timeout: u64,
    /// Who is waiting, e.g. Codex or Claude.
    #[arg(long, value_name = "LABEL")]
    pub holder: Option<String>,
    /// One line shown to other users. Omit sensitive information.
    #[arg(long, value_name = "TEXT")]
    pub message: String,
}

#[derive(Debug, Args)]
pub struct StatusArgs {
    /// Path of any version of the series.
    #[arg(long, value_name = "PATH")]
    pub series: PathBuf,
}

#[derive(Debug, Args)]
pub struct AuditArgs {
    /// The folder to walk; the current one when omitted.
    #[arg(long, value_name = "DIR")]
    pub root: Option<PathBuf>,
    /// Levels below the root. Use 0 for the root alone or unlimited for all levels.
    #[arg(long, value_name = "N|unlimited", default_value_t = xllock::audit::Limits::DEFAULT_DEPTH, value_parser = parse_depth)]
    pub max_depth: usize,
}

fn parse_depth(value: &str) -> Result<usize, &'static str> {
    if value == "unlimited" {
        return Ok(usize::MAX);
    }
    value.parse().map_err(|_| "expected a nonnegative integer or 'unlimited'")
}

#[derive(Debug, Args)]
pub struct UpgradeArgs {
    /// Only report whether a newer release exists: fetch its
    /// release-manifest.json, download no archive, and change nothing.
    #[arg(long)]
    pub check: bool,
}
