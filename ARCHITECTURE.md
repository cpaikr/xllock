# Architecture

**Status: `run` and `status` are implemented (M1), and `upgrade` is
implemented but has not yet replaced a real release.** The consumer skill
[`skills/xllock`](skills/xllock/SKILL.md) is written (M2) and the release
workflow is written but has not run (M3); [PLAN.md](PLAN.md) owns their
status, decisions, open questions, and the next action. Facts about
Windows and Excel were observed in the M0 spike (results in PLAN.md) except
those marked *unverified*.

## Boundaries

```text
skills/xllock ──(xllock …; JSON on stdout)──► crates/xllock-cli ──► crates/xllock
  (M2) when to call, what to do                process contract      series, lock,
  with each refusal                            child process         ledger rules
```

- [`crates/xllock`](crates/xllock/src/lib.rs) owns the rules and starts no
  process; its only I/O is the file system calls the rules need:
  - [series.rs](crates/xllock/src/series.rs): which files form a series,
    oldest to newest, the next name, and where the series' files under
    `.xllock/` are;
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
  - [status.rs](crates/xllock/src/status.rs): `status`;
  - [error.rs](crates/xllock/src/error.rs): one error enum whose variants
    carry what the caller acts on, and the stable codes.
- [`crates/xllock-cli`](crates/xllock-cli/src/main.rs) parses arguments
  (clap derive, [cli.rs](crates/xllock-cli/src/cli.rs), the only command
  reference), joins the Job Object and runs the child
  ([commands.rs](crates/xllock-cli/src/commands.rs)), and owns stdout,
  stderr, and exit statuses ([envelope.rs](crates/xllock-cli/src/envelope.rs)).
  Its second binary, `xllock-test-child`, is the child the process tests run;
  it is not part of a release. [upgrade.rs](crates/xllock-cli/src/upgrade.rs)
  and [release.rs](crates/xllock-cli/src/release.rs) are `xllock upgrade`,
  kept out of the rule crate: the only network access, and the only process
  xllock starts besides the child (the downloaded executable's `--version`).

Excel is outside all of them. xllock never starts Excel, never talks COM,
and never parses a workbook. It reads a workbook's bytes only to hash them,
and the one thing it does to a workbook file is move the child's finished
output from the staging folder into the series folder. The child command
edits the workbook however it likes (a hidden Excel instance, openpyxl,
anything).

The network is outside `run` and `status`: neither makes a request or checks
for releases. Only `xllock upgrade` contacts `github.com`, and it changes
only xllock's own installation folder, never a workbook or `.xllock/`.

## Concepts

- **Series.** Every file in one folder that shares a name, ignoring case,
  once the last `_YYMMDD_HHMM` stamp before the extension (or before a `_`
  suffix) is removed, such as `Lead_261210_1600.xlsx` and
  `Lead_261210_2042.xlsx`. Members are `.xlsx`, `.xlsm`, and `.xlsb`; each
  extension is its own series. The rule restates `xldif`'s `series` module
  and shares its test cases; `.xlsb` is the one difference. Owner files
  (`~$…`) are never members. A series is named on the command line by the
  path of any one of its versions, existing or not.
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
- **Holder.** Whoever runs `xllock run` for the series. One at a time.

## `xllock run`

```text
xllock run --series <path of any version> [--expect-base <file>]
           [--wait <seconds>] [--holder <label>] [--base <file>]
           -- <command> [args…]
```

Before anything else, xllock puts itself into a kill-on-close Windows Job
Object (`win32job`) and keeps the job's only handle open until it exits, so
the child and every descendant start inside it and die with xllock. A
`--base` that is not the file name or path of an existing member of the
series is an invalid invocation (exit status 2). Then, in order:

1. **Lock.** Take the series lock, retrying every 100 ms for up to `--wait`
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
   name the current base when the resolved base is another file. A child
   that computes its edit from `XLLOCK_BASE` at run time does not need the
   flag.
4. **Refuse while open.** Probe every member by opening it for read with no
   sharing; a sharing violation means another program holds it open, as
   Excel does a workbook open for editing. Fail with `open_elsewhere`,
   listing each open member and, when Excel's owner file `~$<name>` names a
   user in plain ASCII, that user. The owner file is read with read, write,
   and delete sharing and never decides anything: one that outlived its
   Excel does not block a run. A workbook opened read-only in Excel holds no
   handle and is not caught, which is intended because it locks nobody out.
   (*Unverified*: that a sync client or virus scanner holding a file briefly
   does not cause false refusals; the owner file's layout after the
   leading length byte, so names that are not ASCII are not reported.)
5. **Refuse an ambiguous latest.** Without `--base`, if the newest member is
   byte-identical to an older member (only members of the same size are
   hashed), it is a copy saved under a newer name. Fail with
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
   fails with `publish_failed`, the staged file stays, and `details.stillRunning`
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
   still running is `publish_failed` without being hashed. Otherwise xllock hashes the staged output and moves
   it to the output name with `renamore::rename_exclusive`, a same-volume
   `MoveFileExW` without the replace flag. It fails if the name is taken and
   while any program still has the staged file open; both, and a staged
   file that cannot be read, are `publish_failed`. On success the empty run
   folder is removed, and if a member newer than the output appeared while
   the child ran (usually the person saving), the result carries a
   `newer_version_exists` warning: the output is published but is not the
   newest. In every other case the staged file stays where it is and the
   error gives its path.
8. **Record and release.** Append the outcome to the ledger, remove the
   holder record, and release the lock. A ledger that cannot be written
   after a successful run is a `ledger_not_written` warning, not a failure.

A refusal in steps 1-5 runs no child and writes no ledger line. A panic
inside xllock unwinds through the guards that remove the holder record and
release the lock, and is reported as `internal_error`.

The lock is held by the `xllock run` process from step 1 to step 8:
preparation, the child, publication, and recording, so a waiting caller
also waits out the hashing and the wait for descendants after the child
exits. There is no separate acquire and release: a caller that forgets
to release, times out, or is killed cannot leave the series locked, because
the operating system drops the lock with the process.

## Files under `.xllock/`

All live in `.xllock/` inside the series folder, keyed by the lowercase
series name and extension (`lead.xlsx` for `Lead_261210_1600.xlsx`), so
every spelling of a series takes the same lock, as membership ignores case.
A series whose name is a Windows reserved device name (`CON`, `PRN`, `AUX`,
`NUL`, `COM0`-`COM9`, `LPT0`-`LPT9`, in any case, and `COM` or `LPT` followed
by a superscript 1, 2, or 3) is refused as an invalid
invocation by `run` and `status`.

- **Lock.** An exclusive operating-system file lock on
  `.xllock/<series>.lock` (std `File::try_lock`, no `unsafe`). The operating
  system releases it when the holder dies. The file has no content.
- **Holder record.** `.xllock/<series>.holder.json`: label (`--holder`),
  pid, run id, start time, base, output, and staged path. Written after the
  lock is taken and removed before it is released. It is a separate file
  because a Windows file lock is mandatory: another process can open a
  locked file but its reads fail. A record whose lock is free was left by a
  killed run and is ignored. In the instant after a new holder takes the
  lock and before it writes its own record, a killed run's leftover record
  can be read as the holder's.
- **Staging.** `.xllock/staging/<run id>/`, one folder per run. xllock never
  deletes a staged workbook; `status` lists the ones failed runs left
  behind.
- **Ledger.** `.xllock/<series>.jsonl`, one line per run that got past the
  checks of steps 1-5, including a command that could not be started
  (`child_failed`, null exit code): finish time, run id, holder label, pid, base and its SHA-256,
  output name, outcome (`published`, `no_output`, `child_failed`,
  `base_modified`, `publish_failed`), the staged output's SHA-256 when there
  was one and it was hashed, and the child's exit code. Lines that do not
  parse are skipped, and an append after a line that was cut short starts a
  new line first.
  When the ledger has entries but none published the newest member with its
  current bytes, that member was saved outside xllock, usually by the
  person; `run` and `status` report it as an `unrecorded_newest` warning and
  carry on, since a person saving a new version is normal.

The files sit beside the workbook, not under a per-user data directory,
because agent harnesses sandbox or virtualize those directories differently
and two harnesses would then not see the same lock.

## What the lock does not cover

- The lock is advisory. A writer that does not call xllock is not stopped;
  the next run reports the version it left behind.
- The person is not a lock holder. They can open or save a version while a
  child runs; the open-elsewhere check narrows that window but cannot close
  it, and the ledger warning is how the result shows up.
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

## `xllock status`

`xllock status --series <path of any version>` reports the members and the
newest, the lock (`held`, and the holder record while held), members open
elsewhere with their owners, the ambiguous-latest condition, staged outputs
of this series (regular files only) left by runs other than one holding the
lock before or after the staging scan, and the last 10 ledger entries. When
the lock is held but the holder record cannot be read, the owner of each
staged folder is unknown, so none is listed and a `staged_not_listed` warning
says so. The
lock reported is the one read after the scan; a run folder that disappears
during the scan is skipped. It holds the lock only for the instant it takes to
test it, so a `run` polling at that instant retries 100 ms later, and a
`run --wait 0` at that instant fails with `locked`. A newest
member held open without read sharing cannot be hashed, so the ambiguity and
ledger checks are skipped for it. It fails only with `no_series`,
`invalid_invocation` (a reserved name), or `io_error`.

## `xllock upgrade`

`xllock upgrade --check` fetches `release-manifest.json` to report whether a
newer stable release exists and whether it has a `win32-x64` archive; it
downloads no archive and changes nothing. `xllock upgrade` installs that release over a receipt-managed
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
`SHA256SUMS` (`<sha256>  <name>` LF lines for the archive and
`install.ps1`), and `release-manifest.json` (`version`, `tag`,
`sourceRevision`, `compiler`, and `targets`, one entry of `target`,
`archive`, `sha256`, `runtimeCertified`).

## Process contract

Follows the automation-facing contract of `xldif` (version `1`).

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
  | `locked` | Another holder kept the lock past `--wait` | `waitedMs`, `holder` (record or null) | Retry later; report who holds it |
  | `base_moved` | The base is not the `--expect-base` file | `expected`, `base` | Compare the two versions, plan the edit again, retry |
  | `open_elsewhere` | A member is open for editing in another program | `open` (`file`, `owner`) | Finish other work, then ask the person once to save and close it |
  | `ambiguous_latest` | Newest member duplicates an older one | `newest`, `duplicates` | Ask which is current; retry with `--base` |
  | `no_series` | Path names no stamped workbook series | `path`, `reason` (`not_stamped`, `no_members`, `no_later_stamp`) | Fix the path |
  | `child_failed` | The child exited non-zero or did not start | `exitCode` (null if not started), `staged`, `baseChanged` | Read the child's output; nothing was published |
  | `base_modified` | The base's bytes changed while the child ran | `base`, `sha256Before`, `sha256After`, `staged` | Nothing was published; tell the person, the base may need restoring |
  | `publish_failed` | The staged output was not moved into the series | `staged`, `output`, `stillRunning` (pids, empty unless that was the cause) | The child left it open, the name was taken, or processes it started outlived the wait; close them and retry |
  | `invalid_invocation` | Arguments do not parse, `--base` names no member, or the series name is a reserved device name (exit 2) | `base` or `name` | Fix the invocation |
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
  `details.staged`. xllock never deletes a workbook.
- A successful `run` returns `series`, `runId`, `holder`, `base`
  (`file`, `path`, `sha256`), `output` (`file`, `path`, `published`,
  `sha256`), `child.exitCode`, and `waitedMs`. Warnings are
  `unrecorded_newest`, `newer_version_exists`, and `ledger_not_written`. A
  failure always has `warnings: []`, as in `xldif`, so a warning found
  before a failing step is not reported.

## What stays in the caller's skill

- Starting Excel safely: a new hidden instance, put into a kill-on-close job
  the script holds so it cannot outlive the script. Opening the base
  read-only, saving to `XLLOCK_OUTPUT`, and closing the workbook before the
  script exits so the staged file can be moved.
- Passing `--expect-base` whenever the edit was planned from an earlier read.
- Not attaching to the person's own Excel for a shared series.
- Checks that depend on a workbook's content, such as a log sheet's row count.
