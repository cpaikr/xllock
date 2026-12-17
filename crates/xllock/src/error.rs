//! Failures, each carrying what the caller needs to act on it.

use std::borrow::Cow;
use std::path::PathBuf;
use std::time::Duration;

use crate::digest::Digest;
use crate::lock::HolderRecord;
use crate::series::NotASeries;

/// Stable failure categories, exposed as `error.code`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorCode {
    Locked,
    BaseMoved,
    OpenElsewhere,
    AmbiguousLatest,
    SeriesAmbiguous,
    SeriesChanged,
    NoSeries,
    ChildFailed,
    BaseModified,
    PublishFailed,
    /// An argument is well-formed but names nothing usable (`--base`).
    InvalidInvocation,
    /// The file system refused something xllock needs, such as `.xllock/`.
    IoError,
}

impl ErrorCode {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Locked => "locked",
            Self::BaseMoved => "base_moved",
            Self::OpenElsewhere => "open_elsewhere",
            Self::SeriesAmbiguous => "series_ambiguous",
            Self::SeriesChanged => "series_changed",
            Self::AmbiguousLatest => "ambiguous_latest",
            Self::NoSeries => "no_series",
            Self::ChildFailed => "child_failed",
            Self::BaseModified => "base_modified",
            Self::PublishFailed => "publish_failed",
            Self::InvalidInvocation => "invalid_invocation",
            Self::IoError => "io_error",
        }
    }
}

/// A member found open for editing in another program.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenMember {
    pub file: String,
    /// From Excel's owner file, when it names someone.
    pub owner: Option<String>,
}

/// How the child ended, when that is a failure.
#[derive(Debug)]
pub enum ChildFailure {
    Exited { code: i32 },
    NotStarted { source: std::io::Error },
}

/// A recorded publication between the expected and resolved versions.
/// The message describes intent. Neither the file nor its contents have
/// been verified at the point where the expectation check fails.
#[derive(Debug, serde::Serialize)]
pub struct PublishedEdit {
    pub base: String,
    pub output: String,
    pub holder: Option<String>,
    pub message: Option<String>,
}

#[derive(Debug)]
pub enum Error {
    /// Another holder kept the lock past `--wait`.
    Locked {
        /// The path the caller named, or `None` when only a grouping
        /// decision or another command's start is in the way.
        series: Option<PathBuf>,
        waited: Duration,
        holder: Option<Box<HolderRecord>>,
    },
    /// The base is not the file the caller planned against.
    BaseMoved {
        expected: String,
        base: String,
        changed_bytes: bool,
        publications: Vec<PublishedEdit>,
    },
    /// `--resolves` names no unresolved unpublished edit.
    InvalidResolves {
        run_id: String,
    },
    /// At least one member is open for editing elsewhere.
    OpenElsewhere {
        open: Vec<OpenMember>,
    },
    /// The caller must resolve suffix membership before choosing a base.
    SeriesAmbiguous {
        members: Vec<String>,
    },
    SeriesChanged,
    /// The newest member is byte-identical to older ones.
    AmbiguousLatest {
        newest: String,
        duplicates: Vec<String>,
    },
    NoSeries {
        path: PathBuf,
        reason: NoSeriesReason,
    },
    /// The child exited non-zero or could not be started; nothing was
    /// published.
    ChildFailed {
        child: ChildFailure,
        staged: Option<PathBuf>,
        base_changed: bool,
    },
    /// The base's bytes changed (or it vanished) while the child ran.
    BaseModified {
        base: String,
        before: Digest,
        after: Option<Digest>,
        staged: Option<PathBuf>,
    },
    /// The staged output was not moved to the output name.
    PublishFailed {
        staged: PathBuf,
        output: PathBuf,
        cause: PublishBlock,
    },
    /// The series name is a Windows reserved device name.
    ReservedName {
        name: String,
    },
    /// `--base` names no member of the series.
    InvalidBase {
        base: String,
    },
    /// `audit --root` names no folder.
    InvalidRoot {
        root: PathBuf,
    },
    Io {
        action: &'static str,
        path: PathBuf,
        source: std::io::Error,
    },
}

/// Why a staged output was not published.
#[derive(Debug)]
pub enum PublishBlock {
    Conflict(String),
    /// Hashing or moving it failed: the name is taken, or a program holds
    /// the file open.
    Io(std::io::Error),
    /// Processes the command started were still running after the wait, so
    /// the staged output could still change; it was not hashed.
    StillRunning {
        pids: Vec<u32>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoSeriesReason {
    NotStamped,
    NoMembers,
    /// The newest member is stamped `991231_2359`; no later stamp exists.
    NoLaterStamp,
}

impl Error {
    /// The error for a path that names no usable series.
    pub fn not_a_series(path: &std::path::Path, reason: NotASeries) -> Self {
        let reason = match reason {
            NotASeries::NotStamped => NoSeriesReason::NotStamped,
            NotASeries::NoMembers => NoSeriesReason::NoMembers,
            NotASeries::ReservedName => {
                let name = path.file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default();
                let name = name.split('_').next().unwrap_or_default().to_owned();
                return Self::ReservedName { name };
            }
        };
        Self::NoSeries { path: path.to_path_buf(), reason }
    }
}

impl Error {
    pub fn io(action: &'static str, path: impl Into<PathBuf>) -> impl FnOnce(std::io::Error) -> Self {
        let path = path.into();
        move |source| Self::Io { action, path, source }
    }

    pub const fn code(&self) -> ErrorCode {
        match self {
            Self::Locked { .. } => ErrorCode::Locked,
            Self::BaseMoved { .. } => ErrorCode::BaseMoved,
            Self::OpenElsewhere { .. } => ErrorCode::OpenElsewhere,
            Self::SeriesAmbiguous { .. } => ErrorCode::SeriesAmbiguous,
            Self::SeriesChanged => ErrorCode::SeriesChanged,
            Self::AmbiguousLatest { .. } => ErrorCode::AmbiguousLatest,
            Self::NoSeries { .. } => ErrorCode::NoSeries,
            Self::ChildFailed { .. } => ErrorCode::ChildFailed,
            Self::BaseModified { .. } => ErrorCode::BaseModified,
            Self::PublishFailed { .. } => ErrorCode::PublishFailed,
            Self::InvalidBase { .. }
            | Self::InvalidResolves { .. }
            | Self::InvalidRoot { .. }
            | Self::ReservedName { .. } => ErrorCode::InvalidInvocation,
            Self::Io { .. } => ErrorCode::IoError,
        }
    }

    /// For people; may change between versions.
    pub fn message(&self) -> String {
        match self {
            Self::Locked { waited, holder, .. } => {
                let who = holder.as_ref().map_or_else(
                    || "another process".to_owned(),
                    |h| match &h.label {
                        Some(label) => format!("{label} (pid {})", h.pid),
                        None => format!("pid {}", h.pid),
                    },
                );
                let mut text = format!("the series is locked by {who}; waited {:.1} s", waited.as_secs_f64());
                if let Some(edit) = holder.as_ref().and_then(|h| h.message.as_ref()) {
                    text.push_str(". Planned edit: ");
                    text.push_str(edit);
                }
                text
            }
            Self::BaseMoved { base, changed_bytes: true, .. } => format!("{base} changed since the edit was planned"),
            Self::BaseMoved { expected, base, .. } => format!("the resolved base is {base}, not {expected}"),
            Self::OpenElsewhere { open } => {
                let files: Vec<String> = open
                    .iter()
                    .map(|m| match &m.owner {
                        Some(owner) => format!("{} (by {owner})", m.file),
                        None => m.file.clone(),
                    })
                    .collect();
                format!("open for editing in another program: {}", files.join(", "))
            }
            Self::SeriesAmbiguous { .. } => "workbook suffixes differ and no rule covers them".into(),
            Self::SeriesChanged => "the grouping rule or candidate files changed".into(),
            Self::AmbiguousLatest { newest, duplicates } => {
                format!("the newest version {newest} is a byte-identical copy of {}", duplicates.join(", "))
            }
            Self::NoSeries { path, reason } => match reason {
                NoSeriesReason::NotStamped => {
                    format!("{} is not a stamped .xlsx, .xlsm, or .xlsb workbook name", path.display())
                }
                NoSeriesReason::NoMembers => format!("no version of {} exists in its folder", path.display()),
                NoSeriesReason::NoLaterStamp => "the newest version's stamp has no later stamp".to_owned(),
            },
            Self::ChildFailed { child: ChildFailure::Exited { code }, .. } => {
                format!("the command exited with status {code}; nothing was published")
            }
            Self::ChildFailed { child: ChildFailure::NotStarted { source }, .. } => {
                format!("the command could not be started: {source}")
            }
            Self::BaseModified { base, after, .. } => match after {
                Some(_) => format!("{base} changed while the command ran; nothing was published"),
                None => format!("{base} could not be read after the command ran; nothing was published"),
            },
            Self::PublishFailed { cause: PublishBlock::Conflict(reason), .. } => {
                format!("nothing was published: {reason}")
            }
            Self::PublishFailed { output, cause: PublishBlock::Io(source), .. } => {
                format!("could not move the output to {}: {source}", output.display())
            }
            Self::PublishFailed { cause: PublishBlock::StillRunning { pids }, .. } => {
                let pids: Vec<String> = pids.iter().map(u32::to_string).collect();
                format!(
                    "processes the command started are still running (pid {}); the output was not published",
                    pids.join(", ")
                )
            }
            Self::ReservedName { name } => {
                format!("the series name {name} is a Windows reserved device name; xllock refuses it")
            }
            Self::InvalidBase { base } => format!("--base {base} is not an existing version of the series"),
            Self::InvalidResolves { run_id } => {
                format!("--resolves {run_id} is not an unresolved unpublished edit of the series")
            }
            Self::InvalidRoot { root } => format!("--root {} is not an existing folder", root.display()),
            Self::Io { action, path, source } => format!("could not {action} {}: {source}", path.display()),
        }
    }

    /// What to do next, when there is a specific recovery.
    pub fn hint(&self) -> Option<Cow<'static, str>> {
        Some(Cow::Borrowed(match self {
            Self::Locked { series: None, .. } => {
                "another xllock command or a person editing in Excel is using this series; use xllock wait on it, then retry"
            }
            Self::Locked { series: Some(series), holder, .. } => {
                let who = match holder {
                    Some(h) if h.manual => "a person is editing in Excel, which can take long",
                    Some(_) => "another writer is saving this series",
                    None => "another writer or a person editing in Excel has the turn",
                };
                return Some(Cow::Owned(format!(
                    "{who}. Keep this running in the background instead of retrying: xllock wait --series \"{}\" \
                     --holder \"<you>\" --message \"<intended edit>\" --timeout 3600. When it returns, repeat status \
                     and read the latest version before planning",
                    series.display()
                )));
            }
            Self::BaseMoved { .. } => {
                "read the current bytes, replan, then pass --expect-base and --expect-base-sha256"
            }
            Self::OpenElsewhere { .. } => "ask the person once to save and close the workbook, then retry",
            Self::SeriesAmbiguous { .. } => {
                "use series show, confirm separate files (series split --by suffix) or versions (series join) with the user, then repeat status"
            }
            Self::SeriesChanged => "repeat series show and check the current grouping before retrying",
            Self::AmbiguousLatest { .. } => "ask which version is current and retry with --base <file>",
            Self::NoSeries { .. } => "pass the path of an existing version, such as Lead_261210_1600.xlsx",
            Self::ChildFailed { .. } => "read the command's output on stderr; the lock is released",
            Self::BaseModified { .. } => "tell the person; the base may need restoring from a backup",
            Self::PublishFailed { .. } => {
                "keep details.staged, close editors, compare with the latest version and replan before retrying; never overwrite or auto-merge"
            }
            Self::InvalidBase { .. } => "pass the file name of an existing version of the same series",
            Self::InvalidResolves { .. } => "read unpublishedEdits in xllock status; another run may have resolved it",
            Self::InvalidRoot { .. } => "pass an existing folder, or omit --root to audit the current folder",
            Self::ReservedName { .. } => "rename the workbook series; names such as CON, NUL, or COM1 are not allowed",
            Self::Io { .. } => return None,
        }))
    }
}
