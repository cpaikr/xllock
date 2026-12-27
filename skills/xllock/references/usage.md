# Using xllock

## Series and names

A series is every file in one folder whose names differ only by the last
`_YYMMDD_HHMM` stamp before the extension or before a `_` suffix, ignoring
case: `Lead_261210_1600.xlsx`, `Lead_261210_2042.xlsx`. Members are `.xlsx`,
`.xlsm`, and `.xlsb`; each extension is its own series. Name a series by the
path of the requested version. From 0.3.0, mixed suffixes including an
absent suffix require a [group decision](../SKILL.md#confirm-the-workbook-group).
Split groups report `series.suffix`, including the leading underscore
or the empty string. Joined groups cover only the confirmed suffixes.

The output keeps the base's spelling with a new stamp
(`Lead_261210_1600_review.xlsx` gives `Lead_261210_1642_review.xlsx`): the
current local minute, or the newest stamp plus one minute when that is not
later. You never choose the output name; read it from
`result.output.path`.

## `status`

`xllock status --series <path>` changes nothing and holds the lock only for
an instant. Its `result` has `members` (oldest to newest), `base` (the
newest), `baseSha256` (null when unreadable), `manualRequested` (waiting
or editing), `lock` (`held`, and `holder` while held), `waiters` (from 0.2.6),
`openElsewhere`, `ambiguousLatest`, `staged` (inactive copies, including
unchanged and interrupted edits), `unpublishedEdits` (from 0.3.3: `runId`,
`finishedAt`, `base`, `staged`), and the last 10
`ledger` entries. It can fail with `series_ambiguous`, `series_changed`,
`no_series`, `invalid_invocation` or `io_error`.

## Activity and waiting (0.2.6)

`xllock activity --series <path>` returns the newest name, current
xllock holder, manual request, waiters and staging directory without
opening workbooks. Treat the visible `[편집중 - …].txt` marker and these
snapshots as advisory. Never use the marker or a staged workbook as a base.

`xllock wait --series <path> --holder <label> --message <text>`
waits for xllock writers and Explorer requests. The timeout defaults to
3600 seconds. Use `--timeout 0` to check once. Success returns `base` and
`waitedMs`. No child runs and no turn is reserved. An ordinary Excel open
can still block a later `run`. Both `wait` and contended `run` show their
labels and messages to the person editing. Registration order is informational.

## Preparing while another session writes

Reconcile once, after the wait, instead of following each version. One
comparison of the version the edit was built from with the latest covers
every version in between.

- A prepared script locates cells by label or header where practical and
  exits non-zero when an expected value or formula is missing. It prints
  only pass or fail and key totals.
- Keep an untouched scratch copy of the version it was built from. A save
  under the same name would otherwise leave nothing to compare with.
- Two large edits to the same area: let one session make both, or agree
  the order with the person first.

Compare with a tool that reads the latest version as a file, for example
`xldif`; never open it in the person's Excel. Read the summary or the
sheets the script touches first, and cell detail only where they overlap.

- No overlap: rerun the script unchanged on the latest version.
- Layout moved: adjust the script to the new positions.
- Same inputs or logic changed: rethink the edit. Ask the person when the
  intentions conflict.

Changes to different cells can still conflict in meaning. After the edit,
the script recalculates and runs the workbook's own checks. If it cannot
recalculate, tell the person those checks did not run. Retest on a
scratch copy of the latest version only when the script changed;
otherwise go straight to `xllock run` with the script as the command. A
failed check exits non-zero, so nothing is published. Pass both
expectations for the version you compared, with the digest of the bytes
you read. If the base moves again, compare again from that version.

## `run`

```text
xllock run --series <path> --message <text> [--expect-base <file>]
           [--expect-base-sha256 <hex>]
           [--wait <seconds>] [--holder <label>] [--base <file>]
           [--resolves <run id>]...
           -- <command> [args...]
```

- `--message` is required from 0.2.0. Use one nonblank line such as
  `"Update BOPM volatility inputs and rebuild the stock price tree"`.
  While the lock is held, look in `status` at `result.lock.holder.message`
  or in a `locked` error at `error.details.holder.message`. The holder
  record or message can be missing.
- `--expect-base`: the file name or path you planned against, compared by
  file name ignoring case. Without it, a version saved after your read
  becomes the base silently.
- `--expect-base-sha256` requires `--expect-base` and checks the planned
  bytes under lock. A name alone misses in-place saves.
- `--holder`: shown to others while you hold the lock, and kept in the
  ledger.
- `--base`: only to settle `ambiguous_latest` with the version the person
  named, or to redo a write that was saved outside xllock (see below).
- `--resolves` (from 0.3.3): the `runId` of an unpublished edit this run
  includes or the person declined. Repeat it for several. It takes effect
  only when the run succeeds, also when the command saves nothing, so a
  declined edit can be settled with a command that does nothing. An id that
  is not unresolved is refused: another run may already include the edit.
  `open_elsewhere` naming the working copy means Excel still has it open.
- Everything after `--` is the command, passed unchanged.

In order, xllock locks, resolves base and output, checks `--expect-base`,
refuses open members, refuses an ambiguous latest, runs the command, waits
until nothing the command started is running, checks that the base's
SHA-256 did not change, rechecks open members and series membership,
and moves the staged file into the series. A refusal
before the command runs publishes nothing and may record a refusal.

On `base_moved`, `error.details.publications` lists known published
versions after the expected file through the resolved base, oldest first.
Each gives `base`, `output`, `holder` and `message`. A writer can start
from an older base. Files saved outside xllock and missing history can
leave gaps. Check the current workbook even when the list is empty.

A successful `result` carries `series`, `runId`, `holder`, `message`,
`base` (`file`, `path`, `sha256`),
`output` (`file`, `path`, `published`, `sha256`),
`child.exitCode`, and `waitedMs`.

## Warnings

A success can carry `warnings[]`; pass them on.

- `unrecorded_newest`: the newest version was saved outside xllock, usually
  by the person. Normal; the run carried on from it.
- `unpublished_edit` (`status`, `wait` and `run`, from 0.3.3): a person's
  Explorer edit ended unpublished, usually with saved changes, because Excel's close could
  not be confirmed, the launcher was lost, or publication was refused. It
  repeats until a run resolves it or its working copy is gone. From `run`
  it means the run did not account for that edit, or the copy was saved
  again while the run worked. It says nothing about your own output: read
  `output.published`.
- `unchanged_output`: the staged file equals the base. Nothing published.
  A verified duplicate may already have been removed.
- `staging_review`: inspect the folder with `cleanup --root <dir>`. Read
  `result.items` and `incomplete`. The default preview writes nothing.
  Report affected paths and expiration warnings promptly. Inactive
  drafts can expire after 14 days even if no other copy exists.
  Never use `--apply` without explicit authorization.
- `staging_expiry`: immediately relay the recovery path and deletion risk
  to the user. Unresolved Explorer edits get at least seven days after
  the first expiration warning, even when an agent receives it.
- `staging_unverified`: an unchanged close could not be confirmed. Keep
  the working copy and check for a late save.
- `newer_version_exists`: another file appeared around the final move.
  Your output was published. Tell the user and compare before continuing.
- `ledger_not_written`: the output is published but the run was not
  recorded.
- `staged_not_listed` (`status` only): the lock is held but its holder
  cannot be read, so leftovers are not listed.

## Versions saved outside xllock

A series is managed once its folder has a ledger, `.xllock/<series>.jsonl`,
which `xllock run` writes. A version that sorts after the ledger's last
published output and that the ledger did not publish was saved outside
xllock. Names only; no workbook is opened.

Both `audit` and `cleanup` default to 12 levels below the root. Pass
`--max-depth 0` for the root alone or a nonnegative integer for a custom
limit. If `walk_incomplete` reports a depth cutoff, use
`--max-depth unlimited` for a full preview within the requested scope.

- `xllock audit [--root <dir>]` lists every managed series under the folder
  (default: the current one) with `lastPublished` and `unrecorded`.
- `xllock hook` is for a hook run after every shell command. Not JSON: it
  prints nothing and exits 0 when all is well or anything fails, and
  reports each new stray version once, on stderr with exit status 2. The
  first call in a folder remembers what is already there without
  reporting it.

When the hook names a file this session saved: compare it with the version
it was built from, then redo the write with `xllock run --base <the version
you read>` or leave it to the user, and tell the user either way. Without
`--base` the stray would be the base and the edit would be applied twice.
Never delete or rename the stray file; it is a version the person may
need. When this session did not save it, ignore the message.

The ledger also records refused runs (`outcome: "refused"` with the
`code`), and every run's `waitedMs`, `childMs`, and `overheadMs`, for
measuring contention afterwards. `status` lists runs only.

## Writing the command

The command is any program: a PowerShell script driving Excel, a Python
script with a file library, anything that reads `XLLOCK_BASE` and writes
`XLLOCK_OUTPUT`.

- Open the base read-only and save the result to `XLLOCK_OUTPUT` (with Excel,
  `SaveAs` to that path). Do not save to the series folder yourself.
- Close the workbook, and quit an Excel you started, before exiting. A file
  still open when the command exits cannot be moved (`publish_failed`).
- Refuse to save over an existing file instead of overwriting it.
- Start a new hidden Excel; never attach to the person's running instance.
  Excel started over COM is launched by DCOM, outside xllock's job, so it
  would survive a killed xllock. Create a Job Object with
  `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`, assign the Excel process to it, and
  keep the job handle open until the script exits. Finding that process
  from `Application.Hwnd` through `GetWindowThreadProcessId` is one way;
  it has not been observed with xllock. Anything such an Excel
  saves after the run ended is never published.
- Exit non-zero when anything failed. A zero exit with no saved output
  publishes nothing and succeeds.
- Checks that depend on the workbook's content stay in the command.

## Shells and encoding

- Windows PowerShell 5.1 misreads a script containing Korean text unless the
  file is UTF-8 with a BOM. Save such scripts with a BOM.
- Git Bash rewrites an argument such as `/c/work/Lead_261210_1600.xlsx` to
  `C:/work/...` with forward slashes, for `--series` and for the command's
  arguments alike. Pass Windows paths, or read paths from the `XLLOCK_*`
  variables inside the command.
- Paths with spaces, parentheses, or Korean text reach the command unchanged
  from PowerShell 7, Windows PowerShell 5.1, and Git Bash.

## Limits

- The lock is advisory: a writer that does not call xllock is not stopped.
- Explorer's **xllock으로 편집** lets the current writer finish and takes
  priority over queued writers. Ctrl+S and close publishes the saved edit.
  Save As can create a separate file or change bytes under the same name.
  After waiting, reread and replan. A finished agent is never restarted.
  Double-click joins this queue only for stamped files with xllock as the
  default handler. A final publication refusal
  leaves the staged file for comparison. Audit sees names only.
- **xllock으로 둘러보기** (0.2.3+) opens the selected file read-only
  without a manual request. A viewer can stay on an older version while
  you publish. Always honor an actual `open_elsewhere` refusal.
- One machine only; a folder shared between machines or synced by OneDrive
  is not covered.
