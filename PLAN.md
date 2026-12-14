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

Settled with the owner on 2026-12-14.

- **License: Elastic License 2.0** (`Elastic-2.0`), as `xldif` and darty.
  [LICENSE.md](LICENSE.md) is darty's text, and the release archive carries
  it beside `xllock.exe`.
- **`xllock upgrade`, ported from darty's.** `upgrade --check` reports
  whether a newer stable release exists and has a `win32-x64` archive and
  downloads nothing; `upgrade` replaces exactly the executable named by the
  `.xllock-receipt.json` the installer writes, after checking the archive
  against `release-manifest.json` and `SHA256SUMS`, its entries, and the
  candidate's `--version`. Kept from darty: one upgrade at a time through a
  lock file beside the executable, the old executable renamed aside as
  `.xllock-old-<pid>.exe` until a later upgrade removes it, refusal when
  writes are redirected to app-private storage, and restore or a named
  recovery step on failure. Dropped: other targets, Unix paths, the release
  cache, and progress lines on stderr. The design is in
  [ARCHITECTURE.md](ARCHITECTURE.md#xllock-upgrade).
- **No automatic release checks.** `run` and `status` never use the network.
  darty's `DARTY_NO_UPDATE_CHECK` disables only its incidental and
  `version --check` checks, never an explicit `darty upgrade`; xllock has
  only the explicit command, so it has no such variable and no cache.
- **Test hooks are debug-only.** `XLLOCK_FIXTURE_RELEASE_ORIGIN` and
  `XLLOCK_FIXTURE_RUNNING_VERSION` (darty's `DARTY_FIXTURE_*`) are compiled
  under `debug_assertions` instead of a cargo feature, so plain `cargo test`
  runs the upgrade tests; `publish.ps1` refuses a release executable that
  names them.
- **Dependencies, as darty's:** `reqwest` (blocking, rustls with the
  platform verifier, so aws-lc-rs and a Tokio runtime come with it, plus
  `system-proxy` so `upgrade` reads the Windows system proxy settings as the
  installer's `Invoke-WebRequest` does), `flate2` (pure-Rust backend), and
  `tar`. The lock is std `File::try_lock`, not darty's `fs4`.
- **The archive rule tolerates added files** (review on 2026-12-14). The
  installer and `upgrade` require one `xllock.exe` and one `LICENSE.md` and
  accept other entries only as plain top-level regular files that are not
  executables, which they never extract or run; directories, links, nested
  paths, and a second `.exe` are refused, within 16 entries. A rule frozen
  into installed clients as "exactly these two files" would make any later
  addition break their `upgrade`. `complete-github-release.ps1` still
  requires each release's exact contents.
- **Verified on 2026-12-14** on this machine with `cargo test`: against a
  loopback fixture release, `--check` reports newer and current releases
  and downloads nothing; `upgrade` replaces the running executable and
  rewrites the receipt; a checksum mismatch or a candidate reporting another
  version leaves the executable and receipt byte-identical; no receipt, a
  mismatched receipt, or a held upgrade lock is refused before any request.
  The release bundle's own evidence is under M3.
  **Unverified:** an upgrade from a real GitHub release (none is published),
  GitHub's redirects to its asset host under `https_only`, the
  `system-proxy` behaviour (whether `upgrade` finds and uses a configured
  system or PAC proxy as `Invoke-WebRequest` does; no proxy was tried), TLS
  inspection in between, and the redirection refusal in a real packaged-app
  shell.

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

### M3 - release (v0.1.1 published 2026-12-14)

Rewritten on 2026-12-14 from the tag-push flow to `darty`'s: **Release** is
dispatched by hand, with no tag for a build-only candidate run or with an
existing `vX.Y.Z` tag to publish it. A tagged run requires a successful `CI`
run on `main` for the tag's exact commit (push or dispatch, by the owner),
reruns the CI checks, builds and certifies the bundle on `windows-2025` with
`scripts/publish.ps1`, and publishes through
`scripts/complete-github-release.ps1` from the only job with
`contents: write`. The bundle is `xllock-<version>-win32-x64.tar.gz`
(`xllock.exe` and `LICENSE.md`), `install.ps1`, `SHA256SUMS`, and
`release-manifest.json`. [docs/release.md](docs/release.md) is the runbook.
Windows x64 only until another target is needed.

Decided: CI evidence is a `ci.yml` run, not `darty`'s `ci/validated-source`
commit status. That status exists in `darty` because its manual checks were
missing from the merge summary; xllock's CI runs on pushes to `main`, so the
run itself is the evidence and no job needs `statuses: write`.

- **Verified locally on 2026-12-14:** both workflows parse as YAML; the
  pinned `checkout`, `upload-artifact` and `download-artifact` SHAs are the
  `v5` tags' commits (read through `gh api`).
  `complete-github-release.tests.ps1` passed on hand-made bundles under
  `.tmp/`: a good bundle, a missing, extra or tampered asset, an installer
  differing from source, an archive with other contents, a manifest of
  another version or commit, a tag that does not match the bundle, a
  prerelease tag, and, against a fake `gh`, a new release, an interrupted
  upload resumed without replacing assets, a published release verified
  without change, differing remote bytes, an incomplete published release,
  an unexpected asset, an uncertain lookup, and a moved tag; the suite's 19
  cases pass.
- **Verified locally on 2026-12-14 with the rewritten `publish.ps1`:**
  `publish.ps1 0.1.0` built the tar.gz bundle, `test-artifact.ps1` passed
  under Windows PowerShell 5.1 (install, reinstall, receipt, a run on
  placeholder files, and the installed executable's offline upgrade
  refusals), and `complete-github-release.ps1 -VerifyOnly` accepted that
  bundle. After the archive-rule change the same run also had the bundled
  installer accept a repacked archive with an extra `THIRD-PARTY-NOTICES.txt`
  and refuse a nested path and a second `.exe`; the installed release
  executable, built with `system-proxy` on a machine with no system proxy
  enabled, reached `github.com` over TLS and reported
  `upgrade_release_invalid` for the missing manifest.
- **Run on GitHub on 2026-12-14:** a candidate run on `main` built,
  certified and uploaded the bundle without creating a tag or release. The
  first tagged run for `v0.1.0` failed at the CI-evidence query: the Actions
  API returned no runs for `head_sha` with `status=success`, so that filter
  was dropped. The second built and certified, then failed in the publisher
  before any draft: its `gh` command array collapsed to a string, a path the
  fake-`gh` suite never took. The fix could not reach the tagged commit, so
  `v0.1.0` stays a tag with no release and the version moved to 0.1.1. The
  `v0.1.1` run passed every job and published the release; its record is in
  [docs/release.md](docs/release.md#windows-validation-records).
- **Unverified:** `actionlint` was not available, so the workflows were not
  linted. The publisher's resume and published-release paths have run only
  against the fake `gh`. An upgrade between two published versions waits for
  the next release, as do proxy use, recovery after a kill mid-replacement,
  and the redirected-storage refusal in a packaged-app shell.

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
- **Third-party notices in the archive.** `xllock.exe` statically links Rust
  dependencies under Apache-2.0, ISC, MIT, and BSD-3-Clause, whose
  attribution terms may require shipping their notices. Decide whether the
  archive carries a notices file beside `LICENSE.md`. The tolerant archive
  rule exists so that adding one later does not break `upgrade` in installed
  versions; `complete-github-release.ps1`'s exact inventory would change
  with it.

## Out of scope

- Merging two forked versions. `xldif` compares them; a person decides.
- Coordination across machines or over a synced folder.
- Stopping a writer that does not call xllock.
