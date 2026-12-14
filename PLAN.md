# Plan

## Why

Engagement workbooks are versioned by saving a new `_YYMMDD_HHMM` file and
never overwriting. Several agent sessions and the person work on the same
workbook at once, and on 2026-12-10 this went wrong in three ways:

- **Forked lineage.** A session found one version open in Excel and a
  different, newer-named file on disk, could not tell which to write to, and
  postponed its write. The newer-named file turned out to be a byte-identical
  copy of an older version.
- **Lost updates waiting to happen.** Two sessions that each read the newest
  file and save a new version produce two branches; nothing merges them.
- **Disturbing the person.** The workaround, editing the workbook the person
  has open, moved their selection and raised Excel's "already exists, replace
  it?" prompt in their window each time a session saved to a taken name.

Instruction prose cannot fix this: turn-taking only works when every writer
follows the same protocol, and atomic locking cannot be done by convention.

## Decisions

Settled with the owner on 2026-12-10.

- **A standalone CLI named `xllock`**, in the `xldif` / `xltop` / `xlclean`
  family, in its own repository. Not part of `xldif`, which is read-only by
  design.
- **Rust**: a cargo workspace with a rule crate and a clap CLI crate, one
  JSON document on stdout, exit statuses 0/1/2, shipped as a standalone
  executable with a repository-owned consumer skill installed by `sjskills`.
  Same shape as `xldif` and `smbs`, and callable from any harness that has a
  shell, without a Python environment.
- **`run`, not `acquire` / `release`.** The lock lives exactly as long as the
  child command. A session that forgets, times out, or dies cannot leave a
  series locked, and no expiry time has to be guessed.
- **The lock unit is the version series**, with the same stamp rule as
  `xldif`'s `series` module.
- **xllock does not touch Excel.** It decides who writes and where the result
  is saved; the child does the editing. The same wrapper therefore serves COM
  scripts and file-library scripts, and does not overlap with any spreadsheet
  skill's guidance on building content.
- **Lock and ledger files sit beside the workbook** in `.xllock/`, because
  per-user data directories are virtualized differently by different agent
  harnesses.
- **Sessions do not edit the person's open workbook.** When any version is
  open in the person's Excel, `run` refuses and the session asks once for it
  to be saved and closed.
- **A duplicate newest file is refused generically** (byte-identical to an
  older member) instead of by workbook-specific checks.

Added in the design review on 2026-12-10.

- **The caller states the version it planned against.** The lock covers the
  write, not the reading and planning before it, so `--expect-base` fails
  with `base_moved` when the newest version is no longer the one the caller
  read. The caller still never chooses the base.
- **The output is staged and published.** The child saves under
  `.xllock/staging/`, and xllock moves the file into the series only after
  the child succeeded and the base is unchanged. A failed or killed run
  therefore never leaves a half-written file as the next base. This loosens
  "writes only under `.xllock/`" by one move of a file the child made.
- **The child dies with xllock.** It runs in a Job Object closed on exit, so
  a harness that kills xllock does not leave a writer running without the
  lock.
- **`--wait` defaults to 10 seconds.** Agent harnesses time a shell command
  out at about two minutes, so the caller retries instead of xllock waiting.
- **The sharing probe decides `open_elsewhere`.** The `~$` owner file only
  names who has the workbook open. The probe is exact for edit-mode opens,
  and an owner file can outlive its Excel when a machine or network drops.
- **The holder record is its own file**, not the content of the lock file,
  which other processes cannot read while it is locked on Windows.
- **xllock checks that the base is unchanged**, by hashing it before and
  after the child, and refuses to publish with `base_modified` otherwise.

Settled by the M0 spike on 2026-12-10.

- **Publish with `renamore::rename_exclusive`.** It fails when the name is
  taken and while the child's Excel still has the staged file open, which
  becomes `publish_failed`. xllock's own code stays free of `unsafe`; the
  crate wraps the one `MoveFileExW` call.
- **The Job Object comes from `win32job`, and xllock joins it first.** xllock
  puts itself in a kill-on-close job before spawning the child, so the child
  and its descendants are in the job from their first instruction, without
  a suspended spawn. Any descendant still running when xllock exits is killed
  with it.
- **The caller's script ties its Excel to the script's life.** An Excel
  started over COM is launched by DCOM outside xllock's job. The script puts
  that Excel process into a kill-on-close job whose handle it holds, so a
  killed xllock kills the script and with it the Excel.
- **The stamp rule is restated, not imported from `xldif`**, with `xldif`'s
  `series` test cases copied as shared cases. The `xldif` crate is
  unpublished and heavy, and lacks the next-name rule.
- **Members are `.xlsx`, `.xlsm`, and `.xlsb`.** `xldif` admits only the
  first two because it parses them. xllock never parses a workbook, the
  probe and owner file behave the same for `.xlsb`, and engagement workbooks
  are also kept as `.xlsb`. This is the one place the rule differs from
  `xldif`'s.

The design these decisions lead to is in [ARCHITECTURE.md](ARCHITECTURE.md).

## Milestones

### M0 - spike (done 2026-12-10)

Observed on this machine (Windows 11, Excel 16 desktop, Rust 1.92) with a
throwaway binary and PowerShell scripts that drove a new hidden Excel over
COM on invented workbooks. Code and raw output are in `.tmp/m0/`
(gitignored; not kept).

- **Verified: `File::try_lock` excludes and is released on kill.** A second
  process got `WouldBlock`; a 100 ms `try_lock` poll took the lock on its
  first retry after the holder was force-killed.
- **Verified: a locked file cannot be read by another process.** Opening it
  succeeds, but `fs::read` fails with os error 33 (lock violation); metadata
  is readable. The holder record stays a separate file.
- **Verified: the sharing probe catches every edit-mode open.** Opening the
  member for read with `share_mode(0)` gave os error 32 for `.xlsx`, `.xlsm`
  and `.xlsb`, for a 122-character name and a name with Korean text,
  parentheses and spaces, while open, after `Save`, and never after `Close`.
- **Verified: the probe does not disturb Excel.** About 1,260 probes in a
  tight loop over 25 seconds while Excel opened, saved and closed the same
  file 15 times: no Excel error and no fallback to read-only.
- **Verified: a read-only open is not caught.** `Workbooks.Open(…, ReadOnly)`
  holds no handle the probe sees and writes no owner file.
- **Verified: owner file shape.** `~$` + the full file name, no truncation at
  122 characters, Korean and parentheses kept; hidden, 165 bytes. Excel holds
  it open while the workbook is open: it is readable only when opened with
  read, write and delete sharing, and its first byte is the length of the user
  name that follows.
- **Verified: no owner file is left after Excel is killed.** It disappeared
  with the force-killed process (delete-on-close), and the probe then passed.
  A stale owner file therefore comes only from a lost machine or network, not
  from a crashed Excel; the probe still decides.
- **Verified: Job Object kill-on-close.** With the `win32job` crate (safe API,
  no `unsafe` in xllock), killing the holder killed its child and a
  grandchild, both when xllock put itself in the job before spawning and when
  it assigned the child afterwards. It worked although the harness already
  runs xllock inside a job of its own.
- **Verified: an Excel started over COM is outside the job.** Its parent is
  `svchost` (DCOM launch); it survived killing the holder. It died with the
  holder when the child script put the Excel process into a kill-on-close job
  whose handle the script held (P/Invoke from PowerShell).
- **Verified: no-replace move.** `renamore::rename_exclusive` (`MoveFileExW`
  without flags; the crate holds the `unsafe`) failed with os error 183 when
  the name existed, leaving both files unchanged, and with os error 32 while
  Excel still had the staged file open. Atomicity is not observable here; a
  same-volume `MoveFileExW` without `MOVEFILE_COPY_ALLOWED` is a single rename.
  Rejected: `hard_link` then `remove_file` published a second link to the file
  Excel still had open; std `fs::rename` replaced an existing file.
- **Verified: Excel saves under `.xllock/staging/<run id>/`** with `SaveAs`
  from a read-only open of the base; the base was released and its hash
  unchanged, and the moved file opened read-write under its final name with
  the edit in it.
- **Verified: arguments and environment reach the child intact.** From
  PowerShell 7.6, Windows PowerShell 5.1 and Git Bash 5.2, a path with spaces,
  parentheses and Korean text arrived unchanged as an argument and in
  inherited and set environment variables, and clap's `last = true` passed
  everything after `--` (including `--series` and a second `--`) to the child.
  Two caveats for callers: Git Bash rewrites a `/c/…` argument to `C:/…` with
  forward slashes, and Windows PowerShell 5.1 misreads a script with Korean
  text unless the file has a UTF-8 BOM.
- **Decided: restate the stamp rule, do not depend on `xldif`.** The `xldif`
  crate is unpublished, pulls in `zip`, `quick-xml` and `serde_json`, keeps
  the stamp split private, and has no next-name rule. xllock restates the
  rule (about 30 lines) and copies `xldif`'s `series` test cases as shared
  cases.
- **Unverified: OneDrive.** The OneDrive folder exists and the sync
  service is installed, but no account is signed in, so no folder is synced.
  Whether the sync client trips the probe, what it does with a locked
  `.xllock/` file, and how AutoSave changes Excel's locking stay open.

### M1 - `run` and `status` (done 2026-12-10)

The workspace (`crates/xllock`, `crates/xllock-cli`), the process contract,
and process tests that run the built binary against temporary folders with a
test child, no Excel. [ARCHITECTURE.md](ARCHITECTURE.md) describes what
exists. Choices made where the design was silent or ambiguous:

- **Failure details go in `error.details`.** The design said a failure's
  child status and staged path are "in the result"; `xldif`'s contract keeps
  `result` null on failure, so they are in a per-code `details` object.
- **Two codes beyond the table.** `invalid_invocation` (exit 2) also covers a
  `--base` that names no existing member, checked before the lock;
  `io_error` covers `.xllock/` or a member that cannot be read, and failing
  to join the Job Object. `internal_error` is a panic, as in `xldif`.
- **The output is newer than every member.** With `--base` choosing an older
  member, the output stamp still follows the newest member, and the output
  keeps the base's spelling around the stamp (prefix, `_` suffix, extension).
- **No later stamp is `no_series`.** After `991231_2359` there is no stamp;
  the newest-plus-one-minute rule rolls into a real calendar date, so an
  out-of-calendar stamp such as `260231_1200` is followed by `260301_1201`.
- **Child failure takes precedence over a changed base**, with
  `details.baseChanged` saying whether the base changed too. A command that
  cannot be started is `child_failed` with a null exit code.
- **The ledger records only runs that passed the checks**, including a
  command that could not be started (`child_failed`, null exit code), with
  an `outcome` instead of a separate published flag. A newest member unknown
  to a non-empty ledger gives the `unrecorded_newest` warning; an empty
  ledger gives none, since the first version is always made outside xllock.
  So the first run after a failed start already warns about a newest member
  made outside xllock, including the very first version.
- **The holder record is written at step 2**, once base and output are
  known, so a `locked` refusal in the instant between lock and record names
  no holder.
- **`status` tests the lock by taking it for an instant**, and skips the
  copy and ledger checks for a newest member it cannot read.
- **The owner name is reported only when ASCII.** Excel could not be driven
  over COM in this session to observe the owner file's layout past the
  length byte, so non-ASCII names are not decoded.
- **The test child is a second binary of the CLI package**, because
  `CARGO_BIN_EXE_*` reaches only the tested package's binaries. M3 ships
  `xllock.exe` alone.
- **The child inherits xllock's stdin.**
- **Nothing the command started is alive when xllock publishes**, checked
  rather than assumed: found in review, a helper left running by the child,
  or started before the child was put in its own job, could otherwise still
  write the staged output or the base. The child's own kill-on-close job
  kills promptly; xllock's job must then hold only xllock within 5 seconds,
  or the run fails with `publish_failed` and the survivors' pids. The
  process test for a helper outside the child's job uses
  `XLLOCK_TEST_SKIP_CHILD_JOB`, read only to stage that case.
- **State files are keyed by the lowercase series name**, so spellings that
  differ in case share one lock even in a case-sensitive folder, and a
  series named after a Windows reserved device name is refused (exit 2).
- **`error.details` is new to the shared contract.** `xldif`'s envelope has
  no such field; recording it as part of contract `1` there, or not, is for
  `xldif` to decide.

Observed while trying it by hand: a child that saves the base unchanged
publishes a byte-identical copy, and the next run then refuses with
`ambiguous_latest`. Whether an Excel save of an unchanged workbook also
gives identical bytes is *unverified* (no Excel save was observed); if it
does not, this matters only for copy-only children. See the open decision
below.

### M2 - consumer side (in progress)

Written on 2026-12-14: [skills/xllock](skills/xllock/SKILL.md), with
`references/usage.md` and `references/installation.md`, from the `error.code`
table, the run sequence, and the caller obligations below. Not yet tried by
an agent on a real series.

Next action: change the `excel` skill's hidden-Excel helper to save to
`XLLOCK_OUTPUT` and hold its Excel in a kill-on-close job.

- In the `excel` skill's source: route writes to a shared series through
  `xllock run`; for such a series replace "work in the user's session or ask
  them to close it" with asking only; make the hidden-Excel helper save to
  `XLLOCK_OUTPUT`, close the workbook before exiting, and refuse to save
  over an existing file instead of overwriting silently. The helper also puts
  its Excel process into a kill-on-close job it holds (the P/Invoke shape
  tried in M0), so that Excel cannot outlive the script.
- Scripts that carry Korean text must be saved as UTF-8 with a BOM if Windows
  PowerShell 5.1 may run them.
- Try it on one engagement, then add two lines to that engagement's
  instructions naming its shared workbooks.

### M3 - release (written, no release cut)

Tag-driven, as in `xlclean`: pushing `v<version>` runs
`.github/workflows/release.yml`, which reuses `ci.yml`, then builds and
certifies on Windows with `scripts/publish.ps1` and creates the GitHub
release from a separate job that alone has `contents: write`. The release
holds `xllock-<version>-win-x64.zip` (only `xllock.exe`), `SHA256SUMS.txt`,
`install.ps1`, and `verify-windows-install.ps1`; the install commands are in
[README.md](README.md#install). Windows x64 only until another target is
needed.

- **Verified locally on 2026-12-14:** `publish.ps1 0.1.0` built the archive,
  and `test-artifact.ps1` rejected a tampered checksum, installed twice under
  Windows PowerShell 5.1, and ran `status`, a publishing `run`, and a
  `base_moved` refusal with the installed executable. `publish.ps1` refused
  a version other than `Cargo.toml`'s and an existing version folder.
  `verify-windows-install.ps1` ran from an independent process and passed
  everything but `PATH` resolution, which was not set up.
- **Unverified:** the workflow itself. No tag has been pushed, so the
  reusable CI call, the artifact hand-off, and `gh release create` have not
  run on GitHub.
- **Before the first release:** the license (open decision below), and
  whether the archive must carry the license and third-party notices of the
  Rust dependencies, as `xlclean`'s does. The installer accepts an archive
  holding `xllock.exe` alone; adding files means changing it.

## Open decisions

- **Unstamped workbooks.** v0 handles stamped series only. Whether a file
  with a `_v3` suffix or no version at all gets a lock, and what its output
  name is, waits for a real case.
- **Synced folders.** Whether the engagement workbooks sit in a folder
  synced by OneDrive or SharePoint. M0 could not test this: no OneDrive
  account is signed in on this machine. If they do, a spike in a synced
  folder decides whether xllock supports it, excludes `.xllock/` from sync, or
  refuses such a folder.
- **The person as the main contention.** The person usually has the workbook
  open, so sessions will be refused by them more often than by each other.
  Watch this in the M2 trial before changing the rule.
- **Default `--wait`.** 10 seconds is a guess; set it from how long real
  write scripts hold the lock and how harnesses time out.
- **Holder label.** Whether a session id or title can be read from the
  harness's environment, or the caller always passes `--holder`.
- **`xltop`.** Its plan wanted an ownership record written by the Excel
  helper. The holder record and ledger here may serve it; decide when xltop
  is built.
- **Identical output.** Whether `run` should refuse to publish an output
  byte-identical to its base (or publish it and have the ledger settle the
  following `ambiguous_latest`). Decide when a real child does this.
- **Owner file layout.** Observe a non-ASCII user name in Excel's owner file
  and decode it, or keep reporting ASCII names only.
- **License.** Not chosen. `xldif` uses Elastic-2.0. The repository is
  public, so the first release (M3) waits for it.

## Out of scope

- Merging two forked versions. `xldif` compares them; a person decides.
- Coordination across machines or over a synced folder.
- Stopping a writer that does not call xllock.
