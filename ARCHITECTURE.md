# Architecture

**Status: Staging cleanup and Explorer session diagnostics are implemented locally, unreleased.
0.3.4 requests exit for a hidden, empty Excel after a failed open
and lets Explorer edit a version marked read-only. 0.3.3 warns about
Explorer edits that ended unpublished. [Checkpoints](#checkpoints)
from F12 came in 0.3.2, folder-local suffix decisions in 0.3.0.**
[PLAN.md](PLAN.md) tracks
the [consumer skill](skills/xllock/SKILL.md), releases, decisions,
open questions, and the next action. Facts about
Windows and Excel were observed in the M0 spike (results in PLAN.md) except
those marked *unverified*.

## Boundaries

```text
skills/xllock ────── CLI / JSON ───────► crates/xllock-cli ──► crates/xllock
explorer/ ────────── manual / pipes ───► process contract      series, lock,
  Windows GUI and Excel                  child process         ledger rules
```

- [`crates/xllock`](crates/xllock/src/lib.rs) owns the rules and starts no
  process; its only I/O is the file system calls the rules need:
  - [series.rs](crates/xllock/src/series.rs): which files form a series,
    oldest to newest, the next name, and where the series' files under
    `.xllock/` are;
  - [rules.rs](crates/xllock/src/series/rules.rs) resolves suffixes and
    coordinates grouping decisions with editors and waiters.
  - [stamp.rs](crates/xllock/src/stamp.rs): the `YYMMDD_HHMM` stamp, its
    order, and the next stamp;
  - [probe.rs](crates/xllock/src/probe.rs): the open-elsewhere probe and the
    owner file;
  - [lock.rs](crates/xllock/src/lock.rs): the series lock and the holder
    record;
  - [ledger.rs](crates/xllock/src/ledger.rs) and
    [digest.rs](crates/xllock/src/digest.rs): the ledger and SHA-256;
  - [run.rs](crates/xllock/src/run.rs): `begin` (steps 1-5 below) and
    `Prepared::finish` (steps 7-8), which bracket the child;
  - [status.rs](crates/xllock/src/status.rs): `status`,
    [activity.rs](crates/xllock/src/activity.rs): `activity`, `wait`
    and live registrations, [indicator.rs](crates/xllock/src/indicator.rs):
    temporary folder indicators;
  - [audit.rs](crates/xllock/src/audit.rs): the bounded walk for managed
    series and the unrecorded-member rule `audit` and `hook` share;
  - [error.rs](crates/xllock/src/error.rs): one error enum whose variants
    carry what the caller acts on, and the stable codes.
- [`crates/xllock-cli`](crates/xllock-cli/src/main.rs) parses arguments
  (clap derive, [cli.rs](crates/xllock-cli/src/cli.rs), the only command
  reference), joins the Job Object and runs the child
  ([commands.rs](crates/xllock-cli/src/commands.rs)), and owns stdout,
  stderr, and exit statuses ([envelope.rs](crates/xllock-cli/src/envelope.rs)).
  [hook.rs](crates/xllock-cli/src/hook.rs) is `xllock hook` and its cache,
  outside the envelope.
  Its second binary, `xllock-test-child`, is the child the process tests run;
  it is not part of a release. [upgrade.rs](crates/xllock-cli/src/upgrade.rs)
  and [release.rs](crates/xllock-cli/src/release.rs) are `xllock upgrade`,
  kept out of the rule crate: the only network access, and the only process
  xllock starts besides the child (the downloaded executable's `--version`).

The Rust CLI never starts Excel, calls COM or parses a workbook.
It reads bytes only for hashing and copy detection. It moves finished
output from the staging folder into the series folder. The child command
edits the workbook however it likes (a hidden Excel instance, openpyxl,
anything).

`run`, `manual`, `series`, `status`, `activity`, `wait`, `audit` and `hook`
never check for releases. Only `xllock upgrade` contacts GitHub,
and it changes only xllock's own installation folder, never a workbook or
`.xllock/`. `audit` writes nothing; `hook` writes one small cache file per
root folder under the system temp folder and nothing else.

## Concepts

- **Family.** Files in a folder with the same prefix before the last
  `_YYMMDD_HHMM` and the same extension, ignoring case. The stamp must
  end the stem or precede an underscore suffix. The parser shares cases
  with `xldif` and also accepts `.xlsb` alongside `.xlsx` and `.xlsm`.
  Owner files (`~$…`) are never members.
- **Series.** A family or one suffix within it, as determined by
  [suffix grouping](#suffix-grouping). A path can name a version that
  no longer exists. A decision requires an existing file.
- **Newest.** The member with the highest stamp; the full file name breaks a
  tie.
- **Base.** The newest member, or the one `--base` names. The child reads it
  and must not change it; xllock hashes it before and after the child.
- **Output.** The base's file name with a new stamp, everything else as the
  base spells it (`Lead_261210_1600_review.xlsx` gives
  `Lead_261210_1642_review.xlsx`). The stamp is the current local minute, or
  the newest member's stamp plus one minute when that is not later. It is
  later than every member, not only the base. The minute rolls over into a
  real calendar date; after `991231_2359` there is none, and `run` fails
  with `no_series`. Holding the lock is what reserves the name.
- **Staged output.** The path the child saves to:
  `.xllock/staging/<run id>/<output file name>`, where the run id is the
  local start time to the millisecond and xllock's pid. It is on the same
  volume as the series, so publishing is a move, and it is not a series
  member, so a half-written file is never anyone's base.
- **Holder.** The admitted writer, either `run` or `manual`. One at a time.

## Suffix grouping

`series show --series <path>` lists all candidate filenames and returns
`mode`, `ambiguous` and `revision` without opening workbooks. The revision
hash covers the rule and ordered names. The default `auto` requires every
suffix to match the selected suffix. Comparison uses lowercase text from
the end of the stamp through the end of the stem, including the initial
underscore. No suffix is the empty string.

`series split --by suffix` gives each suffix independent admission,
waiting, staging discovery and history. `series join` approves just the
current set of suffixes as one series. Both accept `--series <path>` and
`--expect-revision <revision>`. An unfamiliar suffix in a joined family
requires another decision. A split automatically covers future suffixes.
Neither operation rewrites a workbook or its publication history.

`status`, `activity`, `wait`, `manual` and `run` refuse unresolved
families with `series_ambiguous`, even with `--base` or when the
selection sorts last. Check again after waiting and before publication.
A conflict at publication keeps the staged copy. Explorer starts
`manual --require-series-rules` so an old CLI rejects the request.
On ambiguity the broker exits before the launcher offers split, join,
read-only selection or cancel. After saving a decision against the
displayed revision, a fresh broker resolves the selection. An older
selection requires confirmation even after regrouping via the edit menu.
The activity window also provides grouping settings.

## Explorer and `xllock manual`

The separate [launcher](explorer/Launcher.cs) is a Windows GUI built with
the desktop .NET Framework compiler. Its resources include the CLI,
license and [workbook icon](explorer/xllock.ico). The build embeds the
icon with [Win32Icon](https://learn.microsoft.com/en-us/dotnet/csharp/language-reference/compiler-options/resources#win32icon).
Windows resolved the registered open command's executable as the icon
source for `.xlsx` without a separate `DefaultIcon` key.
With no arguments [setup](explorer/Bootstrap.cs) resolves the
registered launcher, a managed custom installation running in place,
then the standard or alternate managed location described in the
[installation guide](README.md#edit-from-explorer). For a fresh install
it uses the standard folder. A download opened with a document also
resolves the installed pair. Registered document opens skip installation.

Setup coordinates with `upgrade` through `.xllock-upgrade.lock`. It checks
the receipt and existing bytes, confirms changes, then stages both files
and the same CLI receipt the installer writes. It checks the embedded
digest and manual protocol before replacing files with rollback backups.
The hash detects corruption. It cannot authenticate an unsigned download.
An interrupted process can leave an incomplete installation. Inspect
the staging directory and repair via the versioned installer if needed.
The CLI archive still contains just one executable.

The [settings window](explorer/Settings.cs) uses the stable installation
path even while running from Downloads. Each Windows user can independently
register the single-selection, non-default verbs `xllock.edit` and
`xllock.activity` together, and `xllock.explore` independently under
`HKCU\Software\Classes\SystemFileAssociations\.<ext>\shell`.
A separate option registers `xllock.Workbook` with a quoted open command,
`Software\xllock\Capabilities` and one named value in
`Software\RegisteredApplications`, all under HKCU. Windows owns the
[default choice](https://learn.microsoft.com/en-us/windows/apps/develop/windows-integration/default-apps-platform).
The launcher opens Settings on request. It checks for active defaults
before unregistering and never writes UserChoice.
[Registration](explorer/Registration.cs) checks exact values and ownership
across all keys before writing, quotes both the executable and `%1`, and
undoes failed changes in reverse order. An interrupted update can leave
partial keys. Foreign or incomplete pairs require inspection. No setting
changes on build, CLI install, upgrade, `--check` or normal launch.

Applying the edit option repairs an older edit-only installation. For
scripted updates, the installed launcher accepts `--upgrade-menu` to add
activity to its own complete edit registration and refresh the access keys
of enabled menus, including browse-only installs. Both upgrade paths
accept the exact original captions and update only their `MUIVerb` values.
Setup and `--check` require manual, activity and series split support.
[Activity](explorer/Activity.cs) refreshes the selected series without
opening Excel. [WaitNotices](explorer/WaitNotices.cs) checks for changes
under `.xllock/waiters` during writable sessions, then queries the CLI
asynchronously. A new group of wait IDs for that edit gets one passive
notice. Mute under `HKCU\Software\xllock\MuteWaitNotices` via Settings.
Losing the reservation stops notices. Notification failure never decides
whether to publish.

The browse menu uses `--explore <path>`. After local path and extension
checks it opens the existing selection via the checked read-only Excel
session in step 4 below. No installation, CLI, reservation, staging,
latest lookup or publication is involved. A writer can proceed while
the view stays open. Loading can transiently conflict with a probe.

The edit menu uses `--edit <path>`. Default Apps uses `--open <path>` and
Open With can pass a bare path. Both open forms require an existing
local selection. Only for `no_series` with reason `not_stamped`, these
forms forward it directly to the machine's registered Excel executable
(App Paths), avoiding shell recursion. The edit menu rejects it.
Real Explorer routing and the Windows Settings link remain unverified.

The launcher starts its sibling CLI without a console or
child job. [manual.rs](crates/xllock-cli/src/manual.rs) speaks a private
UTF-8 pipe protocol. It still prints one final contract envelope on stdout.

1. Reserve `.xllock/<key>.manual` with a process-lifetime file lock. A
   duplicate fails with `locked`. Every `run` attempt takes the writer
   lock and tests the reservation under it. A successful test admits
   that writer. If reserved, release the writer lock before sleeping.
   A request registered after admission lets the writer finish. Waiting
   AI processes never retain a place ahead of a registered person.
2. If busy, send a JSON line on stderr with `event: busy` and the holder
   record or open filename. The Korean dialog defaults to `wait` on stdin.
   A channel waits for cancellation or a 250 ms retry timer. `read` drops
   the reservation and returns the current disk path after a status check.
   EOF or cancel abandons the request, including during handoff. No stale
   file contents or deadlines decide ownership.
3. Under the writer lock, repeat resolution, probes and ambiguity checks.
   Send `event: edit` with absolute `base`, `staged`, `output`, base
   `sha256` and `checkpoint`, the path for the first checkpoint copy. Keep both locks from selection through publication. The
   launcher copies to a new staging path, verifies the digest, then opens
   the copy. Double-click on an older version offers a choice before the
   copy unless the user already chose to wait. Read-only via double-click
   cancels the request and opens the exact selection. Via the edit menu it
   opens the resolved disk version instead.
4. [ExcelSession](explorer/ExcelSession.cs) creates a new COM application,
   rejecting existing PIDs, visible or user-controlled applications and
   populated instances. It requests disabled macros, no external link
   update, no availability notification and the exact read-only mode.
   It verifies full path and mode before making Excel visible. See
   [Workbooks.Open](https://learn.microsoft.com/en-us/office/vba/api/excel.workbooks.open)
   and [AutomationSecurity](https://learn.microsoft.com/en-us/office/vba/api/excel.application.automationsecurity)
   for the Excel 4.0 macro exception. Never kill this process. Ask it to quit only
   after a failed open, and only if it is still hidden, not under user
   control and has no workbooks. If a check fails or Excel rejects the
   call, leave it running. Excel exits once the launcher's error closes.
   After verifying a writable copy, open only `StartupPath\PERSONAL.xlsb`
   read-only with AutomationSecurityByUI and events off, then hide its
   window and restore both settings before tracking saves. A COM failure
   opening this optional book leaves editing available with a warning.
   Read-only sessions and automation children do not use this step.

   During step 4 only, [ExcelRetry](explorer/ExcelRetry.cs) installs an
   [OLE message filter](https://learn.microsoft.com/en-us/windows/win32/api/objidl/nf-objidl-imessagefilter-retryrejectedcall)
   on the launcher's STA. COM retries just the rejected call after 200 ms
   for `SERVERCALL_REJECTED` and `SERVERCALL_RETRYLATER`. All steps share
   ten seconds from the first rejection. This bounds retry scheduling.
   Excel can take longer to complete an accepted call. The filter disables
   retries and restores the previous filter before close tracking. A failed
   open reports the step and writes a best-effort, single-record
   [diagnostic](README.md#edit-from-explorer) outside the workbook folder.
   Document Recovery as a trigger for rejection remains unverified.
5. Track the workbook's COM identity across saves. AfterSave captures
   Save As even before the next poll. BeforeClose alone cannot prove
   closure because it can be cancelled. Require closure evidence as well
   (two collection absences, exit or sustained disconnection). Excel
   reports a cancelled Save As as a failed save, so only the latest save
   decides: a failed last save, or one whose path cannot be read, blocks
   publication, and a later successful save clears it. Busy calls
   and transient file-handle gaps do not release the request. A changed
   destination stays where the person saved it. It joins the series only
   by the normal filename rule. The launcher cancels publication of the
   intermediate copy. An edit event with `cleanup: true` allows a confirmed
   unchanged close to send `unchanged`. Older peers use `cancel`. The broker
   never publishes on either message. It checks for a late save before
   discarding an unchanged copy and warns if verification fails. After
   releasing the reservation on Save As, the launcher shows a three-second
   notice without activating the window. Setting Form.TopMost during
   creation activated the notice despite
   [ShowWithoutActivation](https://learn.microsoft.com/en-us/dotnet/api/system.windows.forms.form.showwithoutactivation?view=netframework-4.8.1)
   in a Windows test. The form sets both extended styles at creation instead.
6. For a saved edit, `closed` on stdin runs the same publication checks
   and ledger path as a successful child. A confirmed publication finishes
   silently unless a warning requires attention. The holder is Explorer and
   `childMs` measures the interactive turn. The result has the run shape.
   Other successful results are `state: cancelled` or `state: read` with
   `path`. A lost launcher pipe releases the locks without publishing and
   records a working copy that differs from the base, cannot be read or is
   still open as an [unpublished edit](#files-under-xllock).
   A killed broker cannot stop a surviving Excel, whose normal working
   file is isolated from the series. Compare any surviving edits manually.

### Excel session diagnostics

[ExcelDiagnostics](explorer/ExcelDiagnostics.cs) records a fresh COM
instance after the launcher verifies its PID, visibility and user control.
Ordinary shell opens, the CLI and automation started by a child do not
write these records. Failures before verification have no process record.
The launcher writes a UTF-8 JSON snapshot by same-directory replacement
under `%LOCALAPPDATA%\xllock\excel-sessions\<excelPid>-<excelStartFileTime>.json`.
On insertion it tries to retain the 128 most recently updated snapshots
and remove temporary writes older than a day. All writes are best effort.

For schema 1, match both `excelPid` and `excelStartFileTime` against a
live process. Creation times are exact Windows FILETIME integers. Read
them as 64-bit integers without rounding. A reader should allow delete
sharing during replacement. Each snapshot includes `version`, `mode`
(`edit` or `readOnly`), `state` and UTC timestamps `updatedAtUtc`,
`openedAtUtc` and `displayedAtUtc`. The latter two start as null.

- For `starting`, `opened` and `displayed`, check `launcherPid` and
  `launcherStartFileTime` before reporting active tracking. If the launcher
  has gone away, the final outcome is unknown.
- `closed` means the launcher confirmed closure of the tracked workbook.
  `openFailed` means startup failed. `unconfirmed` means tracking ended
  without confirming the close. In these states `updatedAtUtc` marks the
  end of tracking. Publication and Excel exit are separate outcomes.

`personal` records the outcome of loading the personal macro workbook.
`workbookCount` reuses the last close or cleanup check when available.
`visibleWindow` reports a visible XLMAIN window at the end of tracking.
Null means unknown. `cleanup` records why the launcher skipped or tried
Quit. `QuitRequested` means the call returned. Nothing reads these
diagnostics to decide admission, publication or whether to close Excel.

### Checkpoints

Since 0.3.2 the launcher passes `--checkpoints`, a hidden handshake that
earlier CLIs reject before admission, and `Registration.CheckCli`
requires `manual --checkpoints --help` to succeed. A new launcher
therefore never talks to an older CLI. During a writable session:

1. ExcelSession subscribes to workbook `BeforeSave` (dispid 1547). For
   `SaveAsUI` true (F12, or the Save button on File > Save As) it only
   sets `Cancel` and records a request. Excel waits for the handler, so
   a prompt shown inside it left Excel showing an OLE wait warning. Excel
   follows the cancel with `AfterSave(false)`, which the session ignores
   instead of treating it as an uncertain save. Ctrl+S (`SaveAsUI` false)
   is unchanged, and a save during a close is never cancelled. Read-only
   sessions do not subscribe. Interception stops once the workbook was
   saved elsewhere or the reservation is lost.
2. On the next poll the launcher shows one prompt owned by Excel's window:
   keep a version and continue, Excel's own Save As, or cancel. Excel
   stays usable. F12 again brings the prompt forward; closing the
   workbook dismisses it. Save As sets a bypass and opens
   `Dialogs(xlDialogSaveAs).Show()`, whose own `BeforeSave` and cancel
   `AfterSave(false)` pass through; a saved destination is handled as
   any Save As. Excel rejecting either call (for example during cell
   editing) only shows a warning; the edit and both locks continue.
3. Keep a version: `Workbook.Save()` under the bypass, then compare the
   working copy (read with read-write sharing while Excel holds it) to the
   current base digest. Unchanged makes no version. Otherwise copy it to
   the announced `checkpoint` path, verify the copy against the working
   copy and send `checkpoint` on stdin. The working copy is never moved.
   The launcher pumps messages while it waits for the reply, so Excel's
   events are not blocked behind the publication.
4. The CLI publishes that copy through the same code as the final
   publication: base digest, protected members with unchanged timestamps,
   unchanged membership, exclusive rename and a ledger line, whose run id
   is `<run id>-<n>`. The output is named for the time of the checkpoint,
   after every member, so checkpoints in one minute get increasing stamps.
   Both locks stay held. On success the published version becomes the
   base: its digest, the member list plus that version, the next output
   name, the holder record and the indicator move on. The holder's
   `staged` path stays the working copy, so wait notices keep matching.
5. The reply is one `event: checkpoint` line with `published`, `output`
   (file, path, sha256) or `error` (code, message, details), `warnings`,
   and always the current `base`, `sha256`, `nextOutput` and the next
   `checkpoint` path. A folder the CLI cannot make after a publication
   does not end the edit; the launcher makes it before copying.
   Each attempt uses a new `<run id>-<n>` staging
   folder, so a copy is never replaced; `status` hides the active
   holder's folders and lists refused copies afterwards.
6. A refused checkpoint publishes nothing and moves nothing; the copy
   stays in staging, the session and both locks continue, and a later
   checkpoint may succeed when the cause was transient (an open member).
   A changed base or a new member keeps refusing, and closing then fails
   the same way, leaving the working copy. The launcher shows the reason
   and the copy's path.
7. Closing compares the working copy with the latest checkpoint. Unchanged
   uses the unchanged close protocol. Changed publishes as before. The final envelope lists
   `checkpoints`. Losing the pipe abandons as before; published checkpoints
   stay.

Excel's title bar keeps the working copy's original name, because the
file Excel holds is never renamed. Renaming the open workbook would need
`SaveAs` to a new staged name and is not done.

## `xllock run`

```text
xllock run --series <path> --message <text> [--expect-base <file>]
           [--expect-base-sha256 <hex>]
           [--wait <seconds>] [--holder <label>] [--base <file>]
           -- <command> [args…]
```

Before attempting the lock, xllock trims `--message` and requires one
nonblank line. A missing or invalid message is `invalid_invocation` (exit
2) and creates no lock or ledger. The message describes the intended edit.
It never determines whether another writer can proceed.

xllock then puts itself into a kill-on-close Windows Job
Object (`win32job`) and keeps the job's only handle open until it exits, so
the child and every descendant start inside it and die with xllock. A
`--base` that is not the file name or path of an existing member of the
series is an invalid invocation (exit status 2). Then, in order:

1. **Lock.** Take the series lock and check manual admission as above,
   retrying every 100 ms for up to `--wait`
   seconds (default 10; a wait too long to represent has no deadline), then
   fail with `locked`, naming the holder from its
   record. The default is short because agent harnesses kill a shell command
   after a timeout of their own, often two minutes; the caller retries
   instead of xllock waiting.
2. **Resolve.** List the series and pick the base and the output name, under
   the lock and from the local time once the lock is held, and write the
   holder record (to a temporary file renamed into place, so it is never
   read half-written). The caller never chooses the base,
   except with `--base`.
3. **Check the caller's expectation.** With `--expect-base` (a file name or
   a path; compared by file name, ignoring case), fail with `base_moved` and
   name the current base when the resolved base is another file.
   `details.publications` lists recorded publications for members after
   the expected file through the resolved base in series order. Each has
   `base`, `output`, `holder` and `message` (null for older entries).
   Matching uses file names, without verifying bytes or ancestry. Only the
   last publication per output name is shown. Missing records are skipped.
   If the expected member is missing, the resolved base is older or the
   ledger cannot be read, the list is empty. A child
   that computes its edit from `XLLOCK_BASE` at run time does not need the
   flag. For an earlier read, also pass `--expect-base-sha256` with
   `--expect-base`. A digest mismatch after hashing during preparation
   returns `base_moved` with `bytesChanged: true` even on the same name.
4. **Refuse while open.** Probe every member by opening it for read with no
   sharing; a sharing violation means another program holds it open, as
   Excel does a workbook open for editing. The probe's own handle gives
   each closed member's size for step 5. Fail with `open_elsewhere`,
   listing each open member and, when Excel's owner file `~$<name>` names a
   user in plain ASCII, that user. The owner file is read with read, write,
   and delete sharing and never decides anything: one that outlived its
   Excel does not block a run. A workbook opened read-only in Excel holds no
   handle and is not caught, which is intended because it locks nobody out.
   (*Unverified*: that a sync client or virus scanner holding a file briefly
   does not cause false refusals; the owner file's layout after the
   leading length byte, so names that are not ASCII are not reported.)
5. **Refuse an ambiguous latest.** Without `--base`, if the newest member is
   byte-identical to an older member (only members of the same size whose
   first 64 KiB match are hashed), it is a copy. Fail with
   `ambiguous_latest` and list them; the caller asks the person and retries
   with `--base`.
6. **Run the child** with `XLLOCK_BASE`, `XLLOCK_OUTPUT` (the staged output
   path), and `XLLOCK_SERIES_DIR` (absolute paths) in its environment and
   xllock's stdin. The child's stdout and stderr both go to xllock's stderr,
   so stdout stays one JSON document. A command that cannot be started is
   `child_failed` with no exit code.

   **No descendant is alive when xllock publishes.** Right after it starts,
   the child is put into a kill-on-close job of its own, and closing that job
   when the child exits kills whatever it left running. Then xllock waits, up
   to 5 seconds, until its own job holds no process but xllock itself. This
   is checked, not assumed, so it also covers a helper the child started
   before it was put in its job, which only xllock's job holds. When
   something had to be killed, the wait also lasts until nothing holds the
   staged output or the base, because a killed process leaves its job before
   its handles close. If a process the command started is still running at
   the deadline, xllock does not hash or publish the staged output: the run
   fails with `publish_failed`. The staged file stays. `details.stillRunning`
   lists the pids. They die when xllock exits. Launched with an inherited
   console, `CREATE_NO_WINDOW`, `DETACHED_PROCESS`, or `CREATE_NEW_CONSOLE`,
   with the test child, PowerShell 7, and `cmd` as children, xllock's job
   held no process but xllock once the child had exited (no console host
   left behind). The limit is a process outside the job, such as an Excel
   started over COM; see "What the lock does not cover".
7. **Publish.** In this order of precedence: a child that exited non-zero or
   did not start is `child_failed` (the details say whether the base also
   changed); a base whose SHA-256 changed or that can no longer be read is
   `base_modified`; a child that exited zero without saving publishes
   nothing and succeeds; a staged output with a process the command started
   still running is `publish_failed` without being hashed. Otherwise hold
   the staged file with delete sharing only while hashing and moving it.
   Empty or unreadable output fails. Identical output returns
   `published: false` and `unchanged_output`. After recording that result
   the broker rechecks the copy and base for safe disposal. Hash the base through a
   retained exclusive handle. When that fails, a readable unchanged base
   still blocks publication. Hold all other members exclusively too,
   checking their last-write times against preparation and listing the
   series again. Sharing violations get a shared 200 ms retry budget to
   allow short reads to finish. Changed membership, older saves detected
   by timestamps and open handles cause `publish_failed` with a conflict
   description. Keep the handles through `renamore::rename_exclusive`,
   a same-volume `MoveFileExW` without replacement. After the move remove
   the empty run folder. A post-move scan still warns with the existing
   `newer_version_exists` code for unexpected additions in the final gap,
   regardless of stamp. A failed move leaves the staged file in place.
8. **Record and release.** Append the outcome to the ledger, remove the
   holder record, and release the lock. A ledger that cannot be written
   after a successful run is a `ledger_not_written` warning, not a failure.

A refusal in steps 1-5 (`locked`, `base_moved`, `open_elsewhere`,
`ambiguous_latest`) runs no child and appends one refusal line to the
ledger, so contention can be measured from the ledgers afterwards. A
`locked` refusal is appended without the lock. Invalid invocations,
`no_series`, and `io_error` are not recorded. A panic
inside xllock unwinds through the guards that remove the holder record and
release the lock, and is reported as `internal_error`.

The lock is held by the `xllock run` process from step 1 to step 8:
preparation, the child, publication, and recording, so a waiting caller
also waits out the hashing and the wait for descendants after the child
exits. There is no separate acquire and release: a caller that forgets
to release, times out, or is killed cannot leave the series locked, because
the operating system drops the lock with the process.

## Files under `.xllock/`

The family key combines the lowercase prefix and extension (`lead.xlsx`
for `Lead_261210_1600.xlsx`). Split series use `split-` and the SHA-256
of the family key, a zero byte and the normalized suffix for locks,
holders and waiters. Status, activity and run identify a split series
by including `series.suffix`.
A series whose name is a Windows reserved device name (`CON`, `PRN`, `AUX`,
`NUL`, `COM0`-`COM9`, `LPT0`-`LPT9`, in any case, and `COM` or `LPT` followed
by a superscript 1, 2, or 3) is refused as an invalid
invocation by `run` and `status`.

- **Decision ledger.** `<family>.series.json` records the current grouping
  via a temporary file and rename. Missing means auto. Malformed or
  redirected rules fail closed. Editors and waiters hold a shared
  `<family>.gate` throughout admission and publication. A decision needs
  exclusive access to the gate and both original locks. Split writers
  also share the original writer lock to exclude overlapping legacy
  writers. Older standalone clients can still pick a wrong base when
  idle. Upgrade all writers together.
- **Lock.** An exclusive operating-system file lock on
  `.xllock/<series>.lock` (std `File::try_lock`, no `unsafe`). The operating
  system releases it when the holder dies. The file has no content.
- **Holder record.** `.xllock/<series>.holder.json`: `manual` (true for the
  Explorer protocol since 0.2.6), label (`--holder`),
  message (`--message`, absent on older writers),
  pid, run id, start time, base, output, and staged path. Written after the
  lock is taken and removed before it is released. It is a separate file
  because a Windows file lock is mandatory: another process can open a
  locked file but its reads fail. A record whose lock is free was left by a
  killed run and is ignored. In the instant after a new holder takes the
  lock and before it writes its own record, a killed run's leftover record
  can be read as the holder's.
- **Staging.** `.xllock/staging/<run id>/`, one folder per run. See [staging cleanup](#staging-cleanup).
- **Ledger.** `.xllock/<family>.jsonl` retains the original append order.
  Status filters run entries by the output name under the active rule.
  A ledger makes its series *managed* for `audit` and `hook`.
  Two kinds of line, told apart by `outcome`:
  - one per run that got past the checks of steps 1-5, including a command
    that could not be started (`child_failed`, null exit code):
    `finishedAt`, `runId`, `holder` (label), `message`, `pid`, `base` and
    `baseSha256`, `output` (name), `outcome` (`published`, `no_output`,
    `child_failed`, `base_modified`, `publish_failed`, and from 0.3.3
    `abandoned`, an Explorer edit whose launcher was lost or could not
    confirm the close, with a null exit code), `outputSha256` when
    the staged output was hashed, `childExitCode`, and from 0.1.2
    `waitedMs` (lock wait), `childMs` (from starting the child to its
    exit), and `overheadMs` (xllock's own time from the start of `main` to
    writing the line, less the wait and the child; it includes the wait for
    descendants and leaves out the append itself, the check for newer
    versions, and printing the result). From 0.3.3 two optional fields:
    `unpublishedEdit`, the working copy's file name when an Explorer edit
    ended with changes that were not published, and `resolves`, the run ids
    of such edits a run accounted for;
  - one per refusal: `finishedAt`, `holder` (the refused caller's label),
    `message` (the refused caller's intent), `pid`, `outcome: "refused"`,
    `code` (`locked`, `base_moved`,
    `open_elsewhere`, `ambiguous_latest`), `waitedMs`, `overheadMs`, and for
    `locked` `heldBy` (`label`, `message`, `pid`, `runId` from the holder
    record, or null when unreadable), for `open_elsewhere` `open` (how many
    members were open). A refusal has no run id, base, or output.

  Lines written before 0.2.0 lack messages, those before 0.1.2 also lack
  timings. Both still parse. Each
  line is appended with one write to a file opened for appending only, so
  lines appended at once by several processes never interleave (observed
  on a local NTFS volume; *unverified* on a network share); a `locked`
  refusal is appended without the lock. Lines that do not parse are
  skipped, so xllock before 0.3.3 ignores `abandoned` lines, and an append after a line that was cut short starts a new line
  first. Readers treat a refusal as publishing nothing:
  `unrecorded_newest`, `audit`, and `hook` look only at run lines.
  When the ledger has run lines but none published the newest member with
  its current bytes, that member was saved outside xllock, usually by the
  person; `run` and `status` report it as an `unrecorded_newest` warning and
  carry on, since a person saving a new version is normal.

  An edit is *unpublished* while a line names its `unpublishedEdit`, that
  file still exists, and no `published` or `no_output` line `resolves` its
  run id. Resolutions count across suffix groups. `run --resolves` refuses
  with `open_elsewhere` while the copy is open, since it may yet be saved.
  It hashes each copy it resolves before the child starts and again before
  its line is written; a copy opened or saved in between stays unresolved
  and the run warns about it, since the run never saw that save.
  `status` lists these as `unpublishedEdits`; `status`, `wait` and
  `run` warn with `unpublished_edit`. This informs and never blocks: only
  the locks govern admission. The launcher's `cancel` (unchanged, or saved
  elsewhere) leaves no line. A killed CLI cannot write one either; its
  working copy is only listed in `staged`.

The files sit beside the workbook, not under a per-user data directory,
because agent harnesses sandbox or virtualize those directories differently
and two harnesses would then not see the same lock.

## Staging cleanup

An admitted session can discard a completed unchanged copy under the
existing locks. The survivor is its current base, including a published
checkpoint. The launcher must confirm closure. A mismatch on
`unchanged` uses abandonment handling and returns `staging_unverified`.
Neither `cancel` nor disconnect discards the copy on close. A later
maintenance pass can expire it.

After successful `run`, `closed` or `unchanged`, release the editing locks
before a best-effort local maintenance pass. Finish listing the immediate
staging directories and choose a random starting entry from the full list.
Give the first inspection up to 50 ms even after slow setup. Later entries
share the original 50 ms soft deadline measured from the start of the pass.
Check deadlines between ledger records and hash chunks. Listing and individual
I/O calls can exceed the budget. No scheduler, cache of
workbook hashes or recursive walk runs on the edit path. `result.staging`
summarizes the pass. The empty `.xllock/staging-review` marker throttles
`staging_review` to once per folder per week. Read-only `status` summarizes
inactive series copies by size and file age without updating the marker.

`cleanup [--root DIR] [--max-depth N|unlimited] [--apply]` uses the audit tree walk, including
folders without ledgers. Preview writes nothing. Apply and automatic
cleanup independently pin grouping, take the writer lock without waiting
and check for a manual reservation. Inspect only identifiable single-file
run directories. Skip busy, ambiguous or unreadable cases. Remove empty
directories nonrecursively on session completion or after disposal.
Leave unattributable empty directories alone.

There are two grounds for removal.

- **Verified duplicate.** No age minimum. Require a matching run record,
  expected output digest and no manual recovery protection. Open a regular
  same-series member outside staging exclusively. Both SHA-256 digests must
  match the expected bytes. Hold the survivor until the staged handle closes.
- **Expired copy** (`expired`). Even a unique draft or identifiable legacy
  copy without a ledger record can expire. Require 14 days since the latest
  of run directory creation, file creation, last write and recorded finish
  when available. Also require 14 days since the folder's first maintenance
  or apply under this policy, tracked by `.xllock/staging-retention-v1`.
  This migration grace period applies only to expiration.

At seven days, maintenance or apply warns about unresolved Explorer edits
with `staging_expiry` and the recovery path. Allow at least seven more days
before expiration, measured from the modification time of
`.xllock/staging-warning-<runId>`. Record the warning only after flushing
stdout. For manual sessions, the launcher also signals warning support
with `XLLOCK_EXPLORER_EXPIRY=1` in the broker environment. Older launchers
cannot start the countdown. Delivery to the caller cannot establish
that a person saw it.
The existing `unpublished_edit` warning remains immediate. Preview and
`status` start neither clock.

Pin the local staging directories against renames. Open the staged file
exclusively and reject redirection and multiple links. `xllock-file`
isolates the Windows handle calls for link count and delete disposition.
Mark the verified staged handle for deletion. Never delete a workbook by
path. The supported environment remains trusted local folders on one machine.

## What the lock does not cover

- The lock is advisory. A writer that does not call xllock is not stopped;
  the next run reports the version it left behind, and `hook` reports it
  after the next shell command in any session that runs the hook.
- Direct Excel opens bypass manual reservation. Protective handles
  cannot prevent creation under another name between enumeration and the
  move, or a later open. A save preserving an older member's timestamp can
  escape detection. Audit and hook compare filenames only. The protocol
  coordinates cooperating writers on trusted local folders. It cannot
  defend against deliberate file substitution or an old writer that
  ignores the reservation.
- A hidden Excel that the child starts over COM is launched by DCOM, not by
  the child, so xllock's Job Object does not contain it. The caller's script
  puts that Excel into a kill-on-close job of its own; the script is in
  xllock's job, so a killed xllock kills the script, which closes its job and
  kills the Excel. A script that skips this lets Excel outlive the lock, and
  because the output is staged, anything such an Excel saves late is never
  published.
- The lock coordinates processes on one machine. A folder shared between
  machines is not covered, and a folder synced by a client such as OneDrive
  is an open decision in [PLAN.md](PLAN.md).

## Visible activity and waiting

After checks pass, `manual` and `run` attempt to create a text indicator
beside the workbooks. Its name uses the proposed output stem and
`[편집중 - 사용자]`, `Codex`, `Claude` or `CLI` (including the extension
for xlsb and xlsm). Never copy arbitrary labels or messages into it.
Only the private staged file receives workbook data. The indicator uses
create-new and delete-on-close. The writer drops it before releasing
the lock. A conflicting file is untouched. Missing or lingering indicators
do not govern admission, publication, version selection or recovery.

`xllock activity --series <path>` reports `series`, `base` (newest name),
`lock`, `manualRequested`, `stagingDir` and `waiters` without probing or
hashing workbooks. This is an advisory snapshot, as is `status`.

`xllock wait --series <path> --message <text> [--holder <label>]`
uses the same 100 ms retry and Explorer priority as `run`. It returns
`base` and `waitedMs` after observing the latest filename under the lock.
It runs no child, writes no ledger and releases the lock before responding.
The default `--timeout` is 3600 seconds. Zero tries once. Timeout returns
`locked`. Callers must still check status, reread, replan and guard the
actual edit. It warns of unpublished edits from the ledger. No FIFO guarantee or host session wake-up is implied.

On contention both commands attempt one delete-on-close registration
at `.xllock/waiters/<pid>-<timestamp>.json`. The registration lasts
through the retry loop. Readers filter by series key, filename and
live sharing restrictions, ignoring incomplete or copied files. Skip
redirected coordination directories for registration and discovery.
Discovery is best effort. Entries are ordered by start time and carry
`label`, `message`, `pid`, `startedAt` and a wait-specific `runId`.

## `xllock status`

`xllock status --series <path of any version>` reports the members and the
newest, its `baseSha256` (null when held unreadably), `manualRequested`
(waiting or editing), `waiters`, the lock (`held` and the holder while
held), members open
elsewhere with their owners, the ambiguous-latest condition, staged outputs
of this series (regular files only) left by runs other than one holding the
lock before or after the staging scan, and the last 10 ledger entries. When
the lock is held but the holder record cannot be read, the owner of each
staged folder is unknown, so none is listed and a `staged_not_listed` warning
says so. The ledger tail shows the last 10 runs with their intended edits
when available. It excludes refusals. The lock reported is the one read
after the scan. A run folder that disappears
during the scan is skipped. It holds the lock only for the instant it takes to
test it, so a `run` polling at that instant retries 100 ms later, and a
`run --wait 0` at that instant fails with `locked`. A newest
member held open without read sharing cannot be hashed, so the ambiguity and
ledger checks are skipped for it. It can fail with `no_series`,
`invalid_invocation`, `series_ambiguous`, `series_changed` or `io_error`.

## `xllock audit`

`xllock audit [--root <dir>] [--max-depth N|unlimited]` lists every
managed series under the root and, for each, the members saved outside
xllock. A series is managed when its folder has a ledger,
`.xllock/<family>.jsonl`. A member is *unrecorded* when it sorts after the
group's highest published output (by stamp, then file name, as the series is
ordered) and the ledger did not publish it. A ledger that published
nothing, holding only failed runs or refusals, has no unrecorded members:
the versions before xllock's first output were all made without it. Names
only: `audit` never opens or hashes a workbook, reads whole ledgers, and
writes nothing.

The breadth-first walk starts at depth zero in the selected root (the
current folder by default). Both `audit` and `cleanup` default to 12 levels
below it. `--max-depth 0` lists only the root. `--max-depth unlimited`
removes the depth limit. The hook retains its fixed limits.
The walk does not enter `.git`, `.tmp`, or
any other dot-folder (it only looks for `.xllock`), `node_modules`,
`target`, or `AppData`, and follows no link or junction.
`walk_incomplete` distinguishes depth truncation from read errors and
suggests `--max-depth unlimited` only for depth truncation. `AppData` is
skipped because no series is managed there and, when the root is a user
profile, it holds most of the folders. A root that is not an existing
folder is an invalid invocation (`details.root`).

The `result` is `root` and `series`, each with `folder`, `name`,
`extension`, optional `suffix`, `lastPublished` (null before publication),
and `unrecorded` (file names, oldest first), in the order the walk found the
folders.

## `xllock hook`

The check for a hook that runs after every shell command in every agent
session on the machine, so its cost is the main constraint. It is
deliberately **outside the process contract**: no JSON, nothing on stdout.

- The root is the current folder. stdin is never read.
- Clean, or any failure (an internal error or panic, a cache or folder
  that cannot be read, the 3-second deadline): nothing printed, exit
  status 0. A hook never breaks or delays a session. The check runs on its
  own thread; at the deadline xllock exits and the thread with it.
- A member that is unrecorded (as `audit` defines it) and that no earlier
  `hook` in this root reported: one paragraph on stderr, exit status 2. It
  names each file by full path (at most 10, then a count) and says it was
  saved outside xllock; if this session saved it, redo the write with
  `xllock run` (see the xllock skill) and tell the user, and do not delete
  it; if this session did not, ignore it.
- An argument it does not know: one line on stderr, exit status 0.
- Each unrecorded file is reported once per cache: the first `hook` in a
  root remembers the unrecorded members already there without reporting
  them, and later ones report only members not yet remembered.

**Cache.** `%TEMP%\xllock\hook-<h>.json`, where `<h>` is the first 16 hex
digits of the SHA-256 of the root's canonical path in lowercase. The walk
also starts from the canonical path, so every spelling of a folder shares
one cache with one spelling of each series folder, and every session in
that root shares it too. It is JSON: `version` (1), `root` (that key; a
mismatch is treated as no cache), `walkedAtMs`, `complete` (whether the
walk listed every folder: none past its limits and none unreadable),
`folders` (those with a `.xllock/` folder), `baseline` (folders still to
be read once without reporting), and `seen` (remembered unrecorded file
names, lowercase, by folder). It covers roots
with no series too, so a negative result is cached and a big tree is not
walked on every command; that is why it cannot live in a project's
`.xllock/`. It is the only file `hook` writes: to `<name>.<pid>.tmp` beside
it, then renamed over it, so a reader never sees half of it. Concurrent
calls are safe; a lost update can at worst report a file once more.

**Each call.** With a cache younger than the TTL (10 minutes, or
`XLLOCK_HOOK_TTL_SECONDS`), a call lists only the cached folders: each
`.xllock/` for ledgers, the folder's members, and each ledger read
backwards to the last publication for a single automatic series. Split,
joined and mixed families require full history because independent
publication times can be out of stamp order. Unconfirmed suffixes are
kept separate for reporting. With no usable cache, or
one past the TTL, it walks the root first, as `audit` does but stopping
after 2 seconds, and saves the cache before reading any folder, so a call
that reaches the deadline after a long walk does not walk again next time;
what it found is kept and the walk is tried again after the next TTL. A
folder found by an earlier walk stays while its `.xllock/` is there, even
if this walk missed it. Every folder a first walk finds, and every folder a
walk finds after an incomplete one (which may just not have reached it), is
put in `baseline`: the first call that reads it remembers its unrecorded
members without reporting them. After a complete walk a new folder is new
to xllock and is reported. A folder that cannot be read keeps what it
remembered and its place in `baseline`. A missing or corrupt cache starts
over like a first call
(remembering silently); a cache that exists but cannot be read now ends the
call silently. If the cache cannot be written at all, every call is a first
call and reports nothing.

(*Unverified*: a shell started by a packaged desktop app can have
`%TEMP%`, which is under `%LOCALAPPDATA%`, redirected to storage only that
app sees. Each such app would then have its own cache, and a file would be
reported once per app rather than once per machine.)

A run publishes its output a moment before it appends the ledger line, so
a hook in another session that reads the folder in between reports that
output as saved outside xllock; the message tells a session that did not
save it to ignore it.

## `xllock upgrade`

`xllock upgrade --check` fetches `release-manifest.json` to report whether a
newer stable release exists and whether it has a `win32-x64` archive; it
downloads no archive and changes nothing. `xllock upgrade` installs that
release over a receipt-managed
installation. The design is darty's `upgrade`, reduced to one Windows
target, with no cache and no automatic check: `run` and `status` never make
a request, and no variable such as darty's `DARTY_NO_UPDATE_CHECK` exists,
because darty's does not disable an explicit upgrade and xllock has no other
release check.

- **Receipt.** The release installer writes `.xllock-receipt.json` beside
  `xllock.exe`: schema 1, `manager: "standalone"`, version, target, the
  executable path, `cpaikr/xllock`, tag, archive name, and the executable's
  SHA-256. `upgrade` manages only an executable whose running version,
  target, canonical path, and digest match it exactly; without a receipt it
  fails with `unmanaged_installation`, otherwise with
  `upgrade_receipt_mismatch`, before creating any file or making a request.
- **Release discovery.** The latest-release asset link
  `github.com/cpaikr/xllock/releases/latest/download/release-manifest.json`,
  then `releases/download/<tag>/` for `SHA256SUMS` and the archive. HTTPS
  only, redirects included. A 404 manifest is `upgrade_release_invalid`
  (no release published); a network failure is `upgrade_source_unavailable`.
- **Verification.** The manifest must name a stable `v<version>` and exactly
  one `win32-x64` entry whose archive is `xllock-<version>-win32-x64.tar.gz`;
  its digest must equal the single `SHA256SUMS` line and the downloaded
  bytes. The archive must hold one `xllock.exe` and one `LICENSE.md`, both
  regular files, in at most 16 entries. Any other entry must be a regular
  file with a plain top-level name (no path separator, drive or stream
  colon, control character, or trailing dot or space, so no `.` or `..`),
  must not repeat another name ignoring case, and must not be another
  `.exe`; it is skipped, never extracted or run. Directories, links, and
  other entry types are refused. The installer applies the same rule and
  extracts only `xllock.exe`. The tolerance lets a later release add files,
  such as third-party notices, without breaking `upgrade` in versions
  already installed; `complete-github-release.ps1` still requires each
  release's exact contents. The staged executable must print
  `xllock <version>` within 10 seconds.
- **Replacement.** Under an exclusive lock on `.xllock-upgrade.lock` beside
  the executable (std `File::try_lock`; a second upgrade fails with
  `upgrade_locked`), after inspecting the receipt again, `upgrade` removes
  leftovers of earlier upgrades, stages `.xllock-new-<pid>.exe` and
  `.xllock-receipt-new-<pid>.json` beside the executable, and refuses a
  staged file whose physical path leaves the installation folder (writes
  redirected to a packaged app's private storage). It renames the running
  `xllock.exe` to `.xllock-old-<pid>.exe`, which Windows allows on one
  volume, moves the new executable into place, then the receipt. The old
  executable cannot be deleted while it runs and stays until a later
  upgrade removes it.
- **Failure and interruption.** A failure before the executable moves leaves
  the installation unchanged (`upgrade_failed`); a failure after it moves
  the old executable back, or reports `upgrade_recovery_required` with the
  move that remains in `error.hint` (`Move-Item -Force` over the new
  executable when it is already in place). A process killed between the two
  renames leaves no `xllock.exe`: rename `.xllock-old-<pid>.exe` back or
  reinstall. Killed between the executable and the receipt, it leaves a
  receipt mismatch that one reinstall repairs.
- **Test hooks.** Debug builds, which `cargo test` runs, read
  `XLLOCK_FIXTURE_RELEASE_ORIGIN` (a plain-HTTP origin in place of
  `https://github.com`, without a proxy) and
  `XLLOCK_FIXTURE_RUNNING_VERSION` (the version the executable claims). A
  release build compiles neither, and `scripts/publish.ps1` refuses an
  executable that names them.

A successful `upgrade` returns `runningVersion`, `latestVersion`,
`installedVersion`, `updateAvailable`, `updated`, `distribution`
(`complete`, or `incomplete_distribution` when the latest release has no
`win32-x64` archive), `target`, `releaseUrl`, `executable` (as the receipt
names it), and `nextStep` (a sentence while an update is available and not
installed, else null). It has no warnings.

The release asset contract, which `scripts/publish.ps1` builds into
`target/publish/<version>/` and `upgrade` reads:
`xllock-<version>-win32-x64.tar.gz` (`xllock.exe`, `LICENSE.md`),
`install.ps1` (`scripts/install/install.ps1` with `@@VERSION@@` filled in),
the optional `xllock-explorer.exe` (managed separately),
`SHA256SUMS` (`<sha256>  <name>` LF lines for all three assets),
and `release-manifest.json` (`version`, `tag`,
`sourceRevision`, `compiler`, and `targets`, one entry of `target`,
`archive`, `sha256`, `runtimeCertified`).

## Process contract

Follows the automation-facing contract of `xldif` (version `1`), for every
command except `hook` (see [`xllock hook`](#xllock-hook)), which runs after
every shell command and so prints nothing when clean and plain text on
stderr with exit status 2 when it reports.

- One newline-terminated JSON document on stdout per invocation:
  `{ok, command, result, warnings, error, metadata}`, with
  `metadata.contract` = `"1"`. `ok` is true exactly when the exit status is
  0; on failure `result` is null and `error` is
  `{code, message, hint?, details?}`. Help and `--version` are plain text,
  and a bare invocation prints the root help with exit status 0. `--pretty`
  indents.
- Exit statuses: 0 success, 1 valid execution that failed, 2 invalid
  invocation.
- Stable `error.code` values callers branch on, with the keys of
  `error.details`:

  | Code | Meaning | `details` | What the caller does |
  | --- | --- | --- | --- |
  | `locked` | Another holder kept the lock past `--wait` | `waitedMs`, `holder` (record or null) | Run the `xllock wait` command in `error.hint` in the background |
  | `base_moved` | The base name or expected hash changed | `expected`, `base`, `publications`, optional `bytesChanged` | Check intervening intent, reread, replan, retry |
  | `open_elsewhere` | A member is open for editing in another program | `open` (`file`, `owner`) | Finish other work, then ask the person once to save and close it |
  | `series_ambiguous` | Unconfirmed suffixes | `members` | Review `series show` and confirm split or join |
  | `series_changed` | Decision or candidate names changed | Empty | Inspect a fresh list and replan |
  | `ambiguous_latest` | Newest member duplicates an older one | `newest`, `duplicates` | Ask which is current; retry with `--base` |
  | `no_series` | Path names no stamped workbook series | `path`, `reason` (`not_stamped`, `no_members`, `no_later_stamp`) | Fix the path |
  | `child_failed` | The child exited non-zero or did not start | `exitCode` (null if not started), `staged`, `baseChanged` | Read the child's output; nothing was published |
  | `base_modified` | The base's bytes changed while the child ran | `base`, `sha256Before`, `sha256After`, `staged` | Nothing was published; tell the person, the base may need restoring |
  | `publish_failed` | The staged output was not moved into the series | `staged`, `output`, `stillRunning`, optional `conflict` | Keep staging, compare current work and replan |
  | `invalid_invocation` | Arguments do not parse, `--base` names no member, `--resolves` names no unresolved edit, `audit --root` names no folder, or the series name is a reserved device name (exit 2) | `base`, `resolves`, `root`, or `name` | Fix the invocation |
  | `io_error` | The file system refused something xllock needs | `path` | Report it |
  | `internal_error` | A bug in xllock | none | Report it |
  | `unmanaged_installation` | `upgrade`: no receipt beside the executable | `executable`, `receipt` | Reinstall with the release installer |
  | `upgrade_receipt_mismatch` | `upgrade`: the receipt does not match this executable | `executable`, `receipt` | Reinstall with the release installer |
  | `upgrade_locked` | `upgrade`: another upgrade of this installation is running | `lock` | Wait, then check again |
  | `upgrade_source_unavailable` | `upgrade`: a release resource could not be downloaded | `url` | Retry later |
  | `upgrade_release_invalid` | `upgrade`: no release, or its manifest, checksums, or this target's archive are missing, malformed, or over their size bound | `url` | Report it; keep the installed version |
  | `upgrade_verification_failed` | `upgrade`: the archive's digest, entries, or reported version are wrong; nothing changed | `asset` | Report it; keep the installed version |
  | `upgrade_failed` | `upgrade`: staging or replacing failed; the installation is unchanged or restored | `executable` | Read the message; retry from an independent terminal if it names redirection |
  | `upgrade_recovery_required` | `upgrade`: the old executable could not be moved back | `executable`, `backup` | Do the move in `error.hint`, or reinstall |
  | `upgrade_unsupported` | `upgrade`: this build is not a stable release for `win32-x64` | `runningVersion` | Reinstall a release |

- After `child_failed`, `base_modified`, or `publish_failed` the lock is
  already released and any staged output is left in place, with its path in
  `details.staged`. [Staging cleanup](#staging-cleanup) can later remove
  verified duplicates and expired drafts.
- A successful `run` returns `series`, `runId`, `holder`, `message`, `base`
  (`file`, `path`, `sha256`), `output` (`file`, `path`, `published`,
  `sha256`), `child.exitCode`, and `waitedMs`. Warnings are
  `unrecorded_newest`, `unpublished_edit`, `unchanged_output`, `staging_review`,
  `staging_expiry`, `staging_unverified`, `newer_version_exists`,
  and `ledger_not_written`. A
  failure always has `warnings: []`, as in `xldif`, so a warning found
  before a failing step is not reported.
- A successful `audit` returns `root` and `series`; its one warning is
  `walk_incomplete`.

## What stays in the caller's skill

- Starting Excel safely: a new hidden instance, put into a kill-on-close job
  the script holds so it cannot outlive the script. Opening the base
  read-only, saving to `XLLOCK_OUTPUT`, and closing the workbook before the
  script exits so the staged file can be moved.
- Passing both expectations for earlier reads and replanning after a wait.
- Not attaching to the person's own Excel for a shared series.
- Checks that depend on a workbook's content, such as a log sheet's row count.
