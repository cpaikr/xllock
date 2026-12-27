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

Settled with the owner on 2026-12-15.

- **Detecting writes that bypass xllock is native to xllock**, with no
  per-project configuration: a series is managed when its folder has a
  ledger. `xllock audit` lists, inside the JSON contract, the members of
  each managed series that sort after the ledger's last published output
  and that it did not publish, by name only. `xllock hook` is the same
  check for a harness's post-command hook (a plugin in another repository
  runs it after every shell command in every session), deliberately outside
  the JSON contract: silent with exit 0 when clean or on any failure, one
  stderr paragraph with exit 2 for a new stray, each reported once.
- **The hook's cost is the main constraint**: under 50 ms in-process with a
  warm cache on a root with 8 managed series of up to 150 members, no full
  tree walk per call, fail open. Its per-root cache lives under the system
  temp folder, because it must also cache roots with no series; this is
  the one write outside `.xllock/` besides `upgrade`.
- **The ledger records refusals and timings**: a line per `locked`,
  `base_moved`, `open_elsewhere`, and `ambiguous_latest` refusal, and
  `waitedMs`, `childMs`, and `overheadMs` on every run, so contention and
  overhead can be measured from the ledgers.

Chosen while building 0.1.2 where the design was silent:

- **`status` leaves refusals out of its ledger tail**, so every entry keeps
  its shape; refusals are for measuring from the ledger file.
- **A refusal line** has `finishedAt`, `holder`, `pid`, `outcome`, `code`,
  `waitedMs`, and `overheadMs`, plus `heldBy` (label, pid, run id, or null)
  for `locked` and `open` (a count) for `open_elsewhere`. Invalid
  invocations, `no_series`, and `io_error` are not recorded.
- **The walk also skips `AppData`.** From the user profile, the walk spent
  its 2 seconds in `AppData` and found 1 of the 9 managed folders; skipping
  it, 8 or 9. No series is managed there.
- **Folder discovery after an incomplete walk is silent**: a folder a later
  walk finds may only have been out of reach (past a limit, or unreadable
  then), so its existing strays are remembered, not reported. After a
  complete walk a new folder is new to xllock and its strays are reported.
  A folder found before stays while its `.xllock/` exists, so what it
  remembers is not lost when a walk misses it. The walk starts from the
  canonical root, and the cache is saved right after a walk. (The last
  three came from an independent review that reproduced a re-report after
  an unreadable folder and after another spelling of the root.)
- **The hook message also says not to delete the file**, and names files by
  full path, at most 10. An unknown `hook` argument is one stderr line with
  exit 0. The hook gives up silently after 3 seconds.
- **Redoing a stray write uses `--base`**: the stray is the newest version,
  so a plain `run` would apply the edit twice.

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
`ambiguous_latest`. An Excel save of an unchanged workbook was later
observed never to be byte-identical (see M2), so this matters only for
copy-only children. See the open decision below.

### M2 - consumer side (in progress)

Written on 2026-12-14: [skills/xllock](skills/xllock/SKILL.md), with
`references/usage.md` and `references/installation.md`, from the `error.code`
table, the run sequence, and the caller obligations below.

Observed in real use on 2026-12-14, verified by the owner's sessions
(counts only): xllock 0.1.1 was used by six sessions across eight series.
Of 18 versions saved after adoption, 17 went through xllock and one
bypassed it, which is what `audit` and `hook` now detect. Three runs ended
`child_failed` and were retried successfully. An Excel save of an unchanged
workbook was never byte-identical (four tries).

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

### M4 - detection and measurement (v0.1.2 published 2026-12-15)

`audit`, `hook`, refusal and timing lines in the ledger, and cheaper `run`
checks; the design is in [ARCHITECTURE.md](ARCHITECTURE.md). Released as
v0.1.2, and the upgrade from v0.1.1 is recorded in
[docs/release.md](docs/release.md#windows-validation-records). The harness
plugin that runs `hook` after each shell call is `xllock-audit` in
`agent-scripts`, installed in Claude Code on the owner's machine on
2026-12-15. It calls `xllock hook` directly, so it needs 0.1.2 on `PATH`.
Unverified: a harness has not yet been seen delivering the hook's report;
sessions load the plugin only when they start.

Next action: read the ledgers of a busy engagement for refusals and
`overheadMs`, and confirm the hook's report in a live session.

Measured on this machine (Windows 11, Core Ultra 5 125H, release build,
temporary step timers removed afterwards; medians; timings vary by about a
third between rounds, so before and after were run interleaved).

- **`run` overhead** (xllock's time less the child and the lock wait) on
  placeholder series of random bytes under `.tmp/`, with a child that
  copies the base, before and after, two rounds each:

  | Series | Before (ms) | After (ms) | Largest steps after |
  | --- | --- | --- | --- |
  | 150 members of 300 KB, all one size | 164, 115 | 66, 58 | duplicate check 21, staged hash 19-21, probe 8-12 |
  | 150 members of about 300 KB | 60, 64 | 39, 41 | probe 14-16, staged hash 10-12 |
  | 24 of 6 MB and a newest of 11 MB | 78, 84 | 76, 89 | staged hash 30, base hash 17 before and after |

  The duplicate check sized each member with its own open (13-16 ms for
  150) and hashed every same-size member in full (72-102 ms for 149). It
  now takes sizes from the probe's handles and hashes only members whose
  first 64 KiB match: 0.07 ms and 21 ms. The ledger's `overheadMs` for the
  same runs was 57, 42, and 85. SHA-256 runs at about 460 MB/s here, and
  the first open of a freshly written file costs 10-30 ms (on-access
  scanning, *unverified* as the cause), so the hashes are what remain.
- **Left as they were**: the probe opens every member (skipping older ones
  would break the guarantee; probing on 8 threads measured no faster);
  the base is hashed before and after the child and the staged output once
  (the guarantees need them); the 10 ms poll for descendants is never
  reached: the wait took 0.1 ms with PowerShell 7 and 5.1 children and
  0.5-1.7 ms when a grandchild had to be killed.
- **Startup**: nothing is initialized before dispatch (the Job Object only
  in `run`, the HTTP client only in `upgrade`); `xllock --version` and a
  hello-world executable both took about 55 ms from PowerShell, and
  `--version` 22-25 ms in later rounds.
- **`hook`** on a bench root under `.tmp/` with 8 managed series of 150
  members, 300-line ledgers mixing runs and refusals, and 3,192 folders:
  warm 10.7 ms in-process (9.1-18.6), 31 ms wall over 20 runs against
  25 ms for `--version`, so process start is about 80% of it. Parsing
  64 KiB ledger tails had taken 8.6 ms of a 17 ms warm call; ledgers are
  now read backwards to the last published line. A walk (no cache) took
  295-390 ms in-process.
- **A real engagement folder** (read-only: `--version`, `status`, `audit`,
  `hook`, with the hook cache in a throwaway folder): 19,318 files, 3,842
  folders, 9 managed series in 9 folders, each with a published output,
  none unrecorded. `audit` 133-221 ms wall; `status` on a series of about
  143 members 30-41 ms (0.1.1: 38-51 ms); `hook` warm 8.3-10.4 ms
  in-process and 22-34 ms wall against 22-25 ms for `--version`; `hook`
  walk 108-156 ms in-process. Rooted at the user profile, the walk stops at
  its 2 seconds (about 129,000 folders outside `AppData`) and found 8 or 9
  of the 9 folders; warm calls there took about 7 ms.

**Unverified**: how a harness treats exit status 2 and the stderr
paragraph (the plugin's to check); whether a packaged agent app redirects
`%TEMP%`, which would make "once per machine" once per app; whether a harness
writing a large hook payload to an unread stdin is affected when xllock
exits without reading it; the 3-second deadline against a stalled network
folder (a thread blocked in the kernel may delay exit); single-write
ledger appends not interleaving on a network share; whether on-access
scanning is what makes the first open of a new file slow.

### M5 - edit messages (v0.2.0, tagged and installed locally)

Decided 2026-12-15. Every `run` requires a one-line `--message` so
sessions working on the same model can spot overlapping edits while
waiting and when replanning. `--holder` remains optional and identifies
the writer. The series lock and expected-base check apply regardless of
the stated intent. [Architecture](ARCHITECTURE.md#xllock-run) describes
the history available on `base_moved` and the limits of that evidence.

This breaks invocations that omit the message. The
[consumer skill](skills/xllock/SKILL.md) uses the holder label for intent
on older installations. Next action for release is to update any external
callers alongside the executable and distribute the skill.

### M6 - Explorer manual editing (0.2.1, local candidate)

Baseline on 2026-12-15, installed 0.2.0 (also tagged locally). With invented
files under `.tmp/manual/`, a paused test child staged `start+AI`. A
second ReadWrite handle sharing Read made status show both the lock and
openElsewhere. Releasing the child still published with no warning. The
later append left `start+User` on the older name and audit found no stray.
This used a Windows file handle, not Excel. That build also noticed a
new member during a run only after the move, and only if newer.

Implementation order and acceptance checks:

1. Harden publication. Compare the member list, hold protective handles
   across final validation and the exclusive move, check the base bytes,
   and preserve staged work on conflict. Reproduce the baseline and
   intervening older and newer stamps as process tests. Expose the newest
   digest in status and check an optional expected digest under lock for
   plans made before a same-name save.
2. Add a per-series OS lock for a manual request. Every AI attempt must
   pass admission while synchronized with registration. Keep the existing
   writer running, serialize duplicate clicks and re-resolve on handoff.
   A separate manual CLI invocation holds the locks for the launcher's
   pipe lifetime, never joins the child job and never drives Excel. Test
   A, waiting B/C, a person, then fresh plans from the saved bytes,
   unrelated series, cancellation, EOF, process death and failures.
3. Build a separate .NET Framework Windows launcher. Show Korean choices,
   intent and elapsed time, automatic wait, explicit verified read-only
   access and the resolved names. Use a fresh Excel instance and a
   checked private working copy. Keep the reservation through confirmed
   open and workbook close, independent of file handles or Save As.
   Publish only changed saves, keep conflicts for recovery, never merge.
   Check idle, stale selection, unsupported names, ambiguous latest,
   spaces, Korean, no save and unavailable Excel without requiring Excel.
4. Ship the optional GUI as a separate checksummed asset beside the CLI
   archive. Keep the CLI installer/receipt and upgrade archive compatible
   with installed clients. Provide per-user registration and removal with
   ownership checks and rollback. Test against isolated keys or a fake
   registry, certify packaging locally and keep all real associations
   intact. Stop before distribution during this initial phase.
5. Run fmt, clippy, tests and isolated Windows/Excel checks where possible.
   Review the shared flow independently, fix findings and reconcile help,
   user guide, release notes, skill and architecture. Record observed
   results, residual advisory limits and outstanding validation here.

Results on 2026-12-15:

- Implemented the [manual protocol](ARCHITECTURE.md#explorer-and-xllock-manual)
  in the CLI and the per-user [launcher](explorer/Launcher.cs) separately.
  The launcher works on a checked private copy, keeps the original and
  leaves unpublished staging files for inspection, even unchanged ones.
  Empty output fails. Byte-identical output never becomes a new version.
  This settles the copy-only child question. Equality is byte equality,
  so a save that rewrites only Excel metadata can produce a version.
- `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings` and
  `cargo test` passed (102 tests). A sandboxed ACL fixture could still
  list a denied directory. The full run passed with the normal Windows
  account and temporary folders under `.tmp/manual/`. The A/B/C fixture
  signals that both waiters actually blocked before registering the
  person. The bypass regression leaves the saved AI copy in staging.
- Independent review led to checking Save As on AfterSave, requiring
  close confirmation, refusing zero bytes, guarding the base during
  hashing and retrying transient sharing conflicts. Updated the agent
  skill to reread and replan on resumption even for the same filename.
- The Windows Forms dialog accepted all three choices with the intended
  default (`.tmp/manual/gui/dialog.png`). The fake registry suite covered
  ownership and rollback at 18 failure points. The UI fixture used the
  real CLI and fake Excel. The offline publisher suite passed 21 cases.
  Local `publish.ps1 0.2.1` and `complete-github-release.ps1 -VerifyOnly`
  passed. The initial dirty-tree build in `.tmp/release-31336/before-settings/`
  and unpacked pair in `target/preview/0.2.1/` predate M7. Do not distribute.
- Observed in isolated desktop Excel with invented Korean filenames under
  `.tmp/manual/gui/` for .xlsx, .xlsm and .xlsb. A throwaway harness ran
  the launcher protocol and Excel adapter, changed a cell in the visible
  working copy, saved, closed and published. A verified read-only reopen
  read the changed cell. Save As to a separate name triggered AfterSave
  before the next poll and retained the intermediate staging copy without
  publishing it. These were programmatic saves in fresh instances, with
  no macros or external links. The dialog and registration were tested
  separately. Excel startup was sometimes slow during the repeated runs.
  At 19:01 four windowless Excel automation processes started during
  validation were still running. The throwaway harness did not log its
  own Excel PIDs, so attribution and full process cleanup are unverified.
  No process was forcibly terminated. Record only the new instance PIDs
  in a future isolated check to distinguish shutdown from workbook close.

M6 ran without registration, system installation, release or push.
Unverified: real Explorer placement, cloud sync, relative external links,
macro behavior and recovery from a crash during Excel's own save. Lock
release enables retries by live agents. It cannot restart a finished one.

### M7 - optional double-click and public release (v0.2.1)

1. Reuse the companion's settings window for two independent per-user
   options. Keep the verb opt-in. Advertise xllock to Default Apps only
   on request. Windows owns the final choice per extension. Test conflicts,
   uninstall and rollback against substitute keys. No machine installation.
2. Route an ordinary local workbook directly to Excel. For a stamped
   selection give an explicit choice between reading the selected older
   version and editing the latest. Never bypass a coordination error.
   Exercise the real CLI with a fake desktop, including wait and cancel.
3. Check delivery of the companion with the existing CLI, refresh the
   usage and installation docs, run offline tests and independent review.
4. Build from the final commit, check CI and the candidate, then publish
   the authorized GitHub release and verify the downloaded assets.

Decisions and checks on 2026-12-15:

- The user authorized push and public release after local validation.
  System installation and changing this account's associations remain
  outside scope. The M6 local build predates the settings window.
- Keep the optional executable separately checksummed. Add `-Explorer`
  to the same installer. CLI-only upgrades preserve its path. Settings
  register the application on request and link to Windows for the
  per-extension choice. No installer wizard or background service.
- Tested the ordinary-file route with a fake desktop and real sibling
  CLI, plus older selection, exact read, ambiguity, busy handoff and
  cancellation. Fake registry tests cover failures during both setup and
  removal. Review found two edge cases. Guard the Open With handler on
  removal and invalidate a cancelled close when Excel is ready again.
- Rust format, clippy and 102 tests passed. Release fixtures passed all
  21 cases. Logs are under `.tmp/release-31336/`. The release build goes
  to `target/publish/0.2.1/`. Verify the candidate and public downloads
  against the tagged source using the [release runbook](docs/release.md).
- The first GitHub candidate (3117e8b) exposed a UTF-8 console preamble
  on the first command in the launcher pipe. Reproduced locally with
  UTF-8 input. Accept the initial BOM and exercise this in the UI test.
- The M7 isolated desktop Excel check under `.tmp/release-31336/isolated/`
  opened and published a new .xlsx, opened the older selection read-only
  and kept Save As separate. All four recorded test PIDs exited. The
  harness supplied the button choices and quit only empty test instances.
- Unverified in real Explorer: settings placement, activation through the
  default association, and forwarding to Excel via App Paths. Use trusted
  local folders only. After release, verify on a consenting test account,
  then update all participating agents and the skill together.

### M8 - standalone Explorer download (v0.2.2)

The v0.2.1 release at 095cb7f passed main CI and the published asset
checks. Launching its GUI alone from the downloaded release reproduced
the missing-sibling error on Apply. A CLI elsewhere on PATH cannot fix it.

1. Embed the matching CLI, version, checksum and license in the GUI asset.
   Keep the CLI archive, receipt, command contracts and release inventory.
2. On first launch install per user offline, reuse a managed installation,
   verify before replacement, coordinate with upgrade and roll back errors.
   Refuse foreign files and downgrades. Register only the stable path.
   No automatic PATH, default association or registry changes on install.
3. Run the downloaded executable in isolation with disposable destinations.
   Check a renamed download, Korean and spaced paths, missing or unrelated
   siblings, repeat launch, repair, upgrade, failure and source removal.
   Verify the installed receipt and checksums against the CLI release.
4. Review independently, update instructions, run local checks and certify
   the GitHub candidate, main CI and public downloads. Do not install on
   the user's account or touch real workbooks.

M8 checks on 2026-12-15:

- The release build includes the CLI and license. Setup is independent
  of PowerShell and PATH. The user confirms the destination and chooses
  the Explorer options separately. Registered opens reuse the installed
  GUI and CLI. The existing archive installer remains available.
- Independent review found that a destination might change while awaiting
  confirmation. Snapshot the files, recheck under the upgrade lock and
  before replacement, then roll back a failed update. Cancellation creates
  no folder. Accept path case differences. Permit removing an existing
  registration even if CLI validation fails.
- Tested with the assembled GUI against temporary paths and fake keys.
  Actual windows under `.tmp/standalone/` showed the confirmation, both
  Explorer options after a 0.2.1 upgrade and settings on a repeat launch.
  The updated CLI reported 0.2.2. No real account registration or default
  app changes. Explorer placement remains unverified.
- Format, clippy and 102 Rust tests passed (`.tmp/release-47684/`).
  The first run observed a 420 ms wait despite correct serialization.
  Synchronize on the second writer's wait signal before timing. Offline
  release fixtures passed 21 cases. Build and verify the release in
  `target/publish/0.2.2/` and check public assets against the source tag.

### M9 - browse a selected workbook (v0.2.3)

1. Add an independent, opt-in **xllock으로 둘러보기** Explorer verb.
   Leave existing edit registrations and Windows defaults untouched.
2. Validate the selected local workbook and open exactly that path with
   Excel's checked read-only mode. Skip installation, the manual broker,
   version resolution, staging and publication. Never fall back to editing.
3. Test old, current, unstamped and missing selections, an active writer
   and a writer starting during viewing. Verify registration, rollback,
   old settings and removal with fake keys. Check a disposable workbook
   in isolated Excel if practical, then review the affected consumers.
4. Document that viewing never follows publications. Start a separate
   edit on the latest version to make changes. No pre-edit version bump.

M9 checks on 2026-12-15:

- Built the launcher. The offline UI, registration, standalone installer
  and 21 release fixtures passed. Review prompted clearer wording for
  viewing without the edit menu and for closing views before upgrading.
- In isolated desktop Excel tests with invented .xlsx, .xlsm and .xlsb
  files, the browse route opened the selected workbook read-only. A
  second manual session opened a staged copy, changed it and published
  a new version with the viewer still on the original value and path.
  The harness supplied the desktop callbacks and used separate Excel
  instances. See `.tmp/explore-check/live.log`. The initial file load
  can still overlap a sharing probe. Keep writer safety checks intact.
- All test books closed. Six of the nine recorded Excel PIDs remained
  without a main window initially despite the harness requesting
  Quit on empty instances. A follow-up before release confirmed all nine
  had exited without intervention. User-driven window closure may differ.
- Format, clippy and 102 Rust tests passed (`.tmp/release-30756/`).
  Real Explorer menu activation remains unverified. Certify v0.2.3 in
  `target/publish/0.2.3/`, check the candidate and main CI, then verify
  the published assets before upgrading the local managed pair. Keep
  the new menu opt-in and preserve the existing Windows default.

### Personal macros in manual edits (v0.2.3)

On 2026-12-15 a fresh COM Excel had the expected StartupPath and zero
workbooks. With StartupPath substituted in a test build, two overlapping
desktop sessions opened the same macro-free PERSONAL.xlsb hidden and
read-only. Hiding a visible window dirtied it, so preserve a clean Saved
flag. Both sessions saved and confirmed closure of their own test copy.
Explorer UI and standalone tests passed. Local 0.2.2 launcher patched
separately, with backup and harness under `.tmp/personal/`. Actual user
VBA execution and trust decisions remain unverified. The combined build
passed format, clippy, 102 Rust tests and Explorer setup, registration and
UI checks (`.tmp/release-37376/`). Use the combined commit for release.

### Rejected Excel startup calls (v0.2.4)

On 2026-12-15 the installed launcher matched the public v0.2.3 asset.
An open failed with `RPC_E_CALL_REJECTED`. An Excel process started at
that time still had no main window about 18 minutes later. An earlier
Excel crash was recorded about two hours before the failure. The exact
call and any connection to Document Recovery remain unverified. Never
close other sessions or dismiss recovery prompts automatically.

The [startup filter](explorer/ExcelRetry.cs) retries only rejected COM
calls. See [the open sequence](ARCHITECTURE.md#explorer-and-xllock-manual)
for scope and timing. Independent review identified that filter cleanup
must not abandon a visible workbook. Disable retries before restoring
the previous filter and keep tracking if OLE refuses restoration.

- Reproduced `0x80010001` using a second Windows STA and an automation
  object. The final probe rejected open and verification calls twice
  each. One read-only open succeeded, the security setting was restored,
  and persistent refusal stopped at 9.95 s from the same retry window.
  See `.tmp/excel-rejection/Probe.cs` and `native.log`. This exercised a
  substitute workbook and real COM. Excel recovery was not induced.
- Format, clippy, 102 Rust tests, Explorer build, setup, registration
  and UI tests passed. The sandbox could list a denied folder. The
  normal Windows run passed in `.tmp/excel-rejection/windows-test.log`.
- Tested replacing an active launcher in isolation with a paused
  `--check` and a fake CLI. Both the running and next checks passed.
  Applied the verified launcher locally, preserving the existing session,
  the managed CLI, its receipt and file associations. Installed `--check`
  passed. The build and backup are `.tmp/excel-rejection/xllock-explorer.exe`
  and `.tmp/excel-rejection/original-0.2.3.exe`. Both report 0.2.3.
  A reinstall from the public release replaces the local fix.

GitHub published v0.2.4. Check the failed step and code if the error recurs.

### Explorer save notifications (v0.2.5)

On 2026-12-15 the launcher test reproduced the modal after Save As.
Normal publication now finishes silently. Save As releases the request
before showing a three-second notice. Warnings still require acknowledgment.
The CLI and file handling are unchanged.

- UI and standalone setup tests passed with the installed 0.2.3 CLI and
  the repository's 0.2.4 release CLI. Registration tests passed. An isolated
  Windows desktop probe reproduced focus theft with Form.TopMost. The
  corrected notice left the test window active and closed in 3.09 seconds.
  See `.tmp/save-notice/Probe.cs`, `probe.log` and `notice.png` in that folder.
  This check used the actual launcher UI without Excel.
- Replaced only the registered local launcher using the installed CLI
  as its embedded payload. Verified both hashes and installed `--check`.
  The build and previous launcher are `.tmp/save-notice/xllock-explorer.exe`
  and `.tmp/save-notice/original-0.2.3.exe`. Both report 0.2.3. Reinstalling
  a public build without this change will replace the local fix.
  The full Excel flow remains unverified for these notifications.

### Explorer workbook icon (v0.2.5)

The launcher now embeds the green workbook and gold padlock at ten sizes
from 16 to 256 pixels. The standalone test rejected the old generic icon
and passed with the local 0.2.3 and repository 0.2.4 builds.

Installed `.tmp/icon/xllock-explorer.exe` locally with the 0.2.3 CLI and
the save notification changes. The previous build is
`.tmp/icon/previous-launcher.exe`. Installed `--check` passed.
After a shell refresh, `SHGetFileInfo` returned the new small and large
icons for `.xlsx` and unchanged Excel icons for `.xlsm` and `.xlsb`.
No registration or default selection changed. The probe, before and
after images and icon drawing source are in `.tmp/icon/`.

The local managed pair now reports 0.2.5.

### Explorer activity and agent handoff (v0.2.6)

On 2026-12-16 the owner chose to keep staging private and expose only
a temporary text indicator beside each actively edited series. Pair
activity with the edit menu. Notify the person once per newly observed
group of waiting agents, with an opt-out. Display Codex and Claude
separately. Keep human priority and the existing publication checks.
See [activity and waiting](ARCHITECTURE.md#visible-activity-and-waiting).

- Waiting uses a live CLI process. The agent skill waits and replans
  after handoff. Strict ordering between agents and resuming closed
  host sessions remain deferred.
- The activity window links to the staging directory for inspection.
  Never automatically publish or delete abandoned workbooks.
- Windows tests use placeholder files. The isolated desktop probe
  exercised simultaneous Codex and Claude waiters and a nonactivating
  notice. See `.tmp/activity-explorer/` for local screenshots and probe
  output. Real Excel interaction and cloud storage remain unverified.
- Next release step: certify and publish only on an explicit release
  request under the [runbook](docs/release.md).

### Suffix grouping (0.3.0, published)

On 2026-12-16 separate exports sharing one timestamp exposed a false
latest selection. Require an explicit split or join for mixed suffixes.
Explorer and CLI use one folder-local decision. Keep published names and
existing history intact. See [grouping](ARCHITECTURE.md#suffix-grouping).
Old standalone clients cannot honor a saved decision. Upgrade all writers
together. No release or installation is implied by merging this change.

Windows process tests use placeholder files. They cover unresolved calls,
a stale decision, publication conflicts, split locks and history, and
rejoining histories with different stamp order. Offline Explorer tests
cover edit, read, cancel and waiting. Real Excel and synced folders remain
unverified. [v0.3.0](https://github.com/cpaikr/xllock/releases/tag/v0.3.0)
shipped on 2026-12-16.

### Explorer access keys (0.3.1, published)

The classic menu now offers X for edit, L for browse and K for activity.
Windows reported A for Copy as path and B for Bandizip. The offline builds
and registration tests passed for the workspace and a local 0.2.6 backport
based on 30cd410. Installed the backport without changing the CLI. See
`.tmp/keys/final/xllock-explorer.exe` and `.tmp/keys/original-0.2.6.exe`.
Shell enumeration showed each key once for all three placeholder formats.
Real keyboard activation and cloud-specific menus remain unverified.
[v0.3.1](https://github.com/cpaikr/xllock/releases/tag/v0.3.1) shipped
on 2026-12-16.

### Checkpoints from F12 (0.3.2, published)

On 2026-12-17 the owner approved keeping a version without closing:
F12 / Save As offers to publish the current state as the next version and
keep editing in the same window with both locks held. Rejected: a version
on every Ctrl+S (floods the folder), automatic close and reopen (loses
undo and position), and copying into the series folder without the CLI
(the membership check then refuses the final publication). No add-in,
macro or keyboard hook; the launcher uses the workbook `BeforeSave`
event. Design and protocol: [checkpoints](ARCHITECTURE.md#checkpoints).

Chosen where the brief was silent:

- **Save, then copy**, not `SaveCopyAs`: the version is byte-identical to
  the working copy, so the digest checks see "nothing saved since".
- **The CLI names the copy path** (`<run id>-<n>` staging folders) and the
  launcher only reports `checkpoint`, so stdin stays one word per line and
  a copy is never replaced.
- **A refused checkpoint keeps the session**: nothing published, copy
  kept, base unchanged, locks held. Closing later runs the same checks.
- **Members after a checkpoint** are the old list plus the published
  version, not a fresh listing, so a version that appeared from elsewhere
  keeps blocking publication as it would have before.
- **Compatibility** uses a hidden `--checkpoints` flag that older CLIs
  reject, also checked by `Registration.CheckCli`. The installed 0.3.1
  CLI exits 2 for `manual --checkpoints --help`.
- **Title bar wart accepted**: Excel keeps showing the working copy's
  original name.

Observed in real Excel on 2026-12-17 (Microsoft 365 desktop, a new COM
instance on an invented workbook, throwaway probe in `.tmp/probe/`):

- `BeforeSave` arrives through `ComEventsHelper.Combine`. F12 and the Save
  button on the File > Save As page give `SaveAsUI` true; opening that page
  fires nothing; Ctrl+S gives false. Cancelling is followed at once by
  `AfterSave(false)`.
- A prompt shown inside the handler did not take focus and Excel showed an
  OLE wait warning to the owner. Prompting on the next poll instead, owned
  by Excel's window: no warning with the prompt open 88 s or Excel's Save
  As dialog open 78 s; the prompt took keyboard focus 5 of 5 times; Excel
  stayed editable, F12 again was cancelled without a second prompt, and
  closing the workbook dismissed the prompt.
- `Save()` from the launcher took 52 ms and fired `BeforeSave(false)`.
  With the workbook open, a read with read sharing failed, read-write
  sharing and `File.Copy` worked, and the copy matched the working copy.
- `Dialogs(5).Show()` fires `BeforeSave(SaveAsUI=true)` at once; cancel
  gave `AfterSave(false)` and `False`, saving gave `AfterSave(true)`,
  `True` and a changed `FullName`.
- After `Quit()` with no workbooks, the probe's Excel processes stayed
  alive without windows for a while (Kutools loads even in COM instances).

Checks: `cargo fmt --check`, clippy, `cargo test` (5 new protocol tests:
checkpoint then close with and without changes, several in one minute, a
competing writer kept out, refusals, lost pipe), the offline Explorer
build, bootstrap, registration and UI tests (fake Excel checkpoints).
An independent review found that Excel rejecting the Save As dialog
ended the edit session (and with it both locks) while Excel stayed open,
and that a staging folder failure after a published checkpoint did the
same without a reply. Both now warn and continue. The launcher also
pumps messages while waiting for the CLI, and never cancels a save that
Excel's close prompt requests. With four `--help` launches of the staged
CLI, `Bootstrap`'s `File.Replace` of that CLI failed with a sharing
violation in 3 of 5 runs (0 of 8 for the base commit). `CheckCli` now
checks `manual --checkpoints` in place of `manual`, keeping three
launches; 5 of 5 then passed. The cause of the lingering handle is not
established.
End-to-end pass, 2026-12-17, by the owner by hand in real Excel with the
built launcher and CLI on an invented series (`.tmp/f12-e2e/`): two
kept versions then Ctrl+S and close produced `0900 -> 1621 -> 1622 ->
1623`, each ledger line `published` from the previous version with run
ids `<run>-1`, `<run>-2` and `<run>`, and no staging leftovers. F12 with
nothing changed published nothing. The owner reported the second button
cut to "다른 이름으로 저"; the prompt now sizes itself to its text, and
an offscreen rendering showed every caption whole. Closing right after a
checkpoint (expected: no duplicate) was not exercised in real Excel; the
protocol test covers it. Two later runs were set aside by the owner as
not done properly.
[v0.3.2](https://github.com/cpaikr/xllock/releases/tag/v0.3.2) shipped
on 2026-12-17.

### Unpublished Explorer edits (0.3.3, published)

On 2026-12-17 a saved Explorer edit was not published because the launcher
could not confirm Excel's close. The lock was released, the ledger had no
line, and `status` still named the older version as the base. The waiting
agent had also retried `run` and asked the person instead of using
`xllock wait`, which the `locked` hint did not mention.

- The CLI records the edit when the launcher's pipe is lost, and
  `status`, `wait` and `run` warn until `run --resolves <run id>` or the
  working copy is gone. A copy saved again during that run stays
  unresolved. Warnings, not a refusal: only the locks govern
  admission.
- The `locked` hint gives the `xllock wait` command and says when a person
  holds the turn.
- The likely cause of the unconfirmed close is fixed separately, see
  [Cancelled Save As](#cancelled-save-as-blocked-publication-033-published).

Checks: eight protocol tests in `tests/manual/unpublished.rs`; not exercised
with real Excel.

Track certification and publication in the [release runs](https://github.com/cpaikr/xllock/actions/workflows/release.yml)
under the [release runbook](docs/release.md).

### Cancelled Save As blocked publication (0.3.3, published)

A real Explorer session on 2026-12-17 saved with Ctrl+S, closed, and was
refused as an uncertain save; the staged copy stayed unpublished.
Observed in desktop Excel with an invented workbook under
`.tmp/close-debug/`: F12 then Cancel raises `AfterSave(Success=false)`,
and the flag never cleared, so every later save and close was refused.
Ctrl+S then Ctrl+W, the unsaved-changes prompt, and the title-bar X
all published. The latest save now decides; the same keystrokes then
published. That the failed session cancelled a Save As is inferred,
not observed. Each Excel instance started for a session also stays
running after its workbook closes, as an empty window or hidden.

[v0.3.3](https://github.com/cpaikr/xllock/releases/tag/v0.3.3) shipped
on 2026-12-17.

### Failed open left a hidden Excel (0.3.4)

On 2026-12-21 a malformed workbook was refused with `0x800A03EC` and each
attempt left an empty, hidden Excel running. Reproduced with an invented
workbook holding two `pageMargins` elements (`.tmp/manual/leak/`), in edit
and read-only mode: the instances outlived the launcher. The owner approved
a narrow exception to never quitting Excel, described in step 4 of
[ARCHITECTURE.md](ARCHITECTURE.md). With it, both instances were gone after
the launcher exited, while those from the earlier build remained. They stay
while the error dialog is open because the launcher still holds references.
The dialog also names possible file damage for this code. Instances left
after a normal close are unchanged. Not yet checked through real Explorer.

A check for the same pattern found a second trigger. A base with the
Windows read-only attribute passed it to the working copy, so Excel opened
the copy read-only, the launcher refused it, and a hidden Excel stayed with
the workbook open. The launcher now clears the attribute on the copy, and a
workbook opened in the wrong mode is closed unsaved before the error. One
probe of closing the window with no edits did not reproduce the instance
left after a normal close: Excel exited within 15 seconds. Failures after
PERSONAL.xlsb is loaded still leave the hidden instance running.

### Explorer session diagnostics (implemented locally, unreleased)

Three hidden Excel processes observed on 2026-12-23 had no reliable
record of which application started them. Explorer now writes local
[session snapshots](ARCHITECTURE.md#excel-session-diagnostics) so aitasks
can match future instances by PID and creation time. A snapshot describes
the tracked workbook session. It cannot establish whether other workbooks
are safe to close. No change to cleanup, publication or the CLI.

Checks on 2026-12-23:

- Format, clippy, Rust tests, offline Explorer build, UI, bootstrap and
  registration tests passed. The Windows permissions test needed the
  normal user account. Independent review found two retention issues.
  Failed writes now clean up their temporary files, and inserting a
  previously evicted snapshot prunes older records again.
- A two-process check matched the writer's creation times against the
  aitasks process sample and read both displayed and closed states.
  With logs redirected to `.tmp/session-check/`, fresh desktop Excel
  probes recorded a missing file as openFailed with Quit requested and
  a window close on an invented read-only workbook as closed without
  requesting Quit. Both reported zero workbooks and no visible window.
  Both Excel processes exited within 20 seconds of their probe ending.
  The aitasks reader recognized both snapshots.

Next, observe writable sessions with PERSONAL.xlsb and another workbook,
including cancelled closes, through the installed Explorer and tray panel
after rollout. The probes bypassed the shell and did not reproduce a
long-lived hidden process. Investigate the next matched survivor before
considering any change to the quit policy.

### Staging maintenance (implemented locally, unreleased)

On 2026-12-23 the owner chose [14-day staging retention](ARCHITECTURE.md#staging-cleanup)
during normal use, without a scheduled task. Inactive drafts can expire
even when unique. Protect published versions indefinitely. Allow early
removal of verified duplicates, give existing folders a migration grace
period for expiration and warn before expiring unresolved Explorer edits.
Review reminders start after a week regardless of file count or size.

Windows tests use synthetic bytes, held handles, hard links, a fake
desktop and the child process fixture. Rerun the timing probe with
`cargo test --release -p xllock maintenance_timing -- --ignored --nocapture`.
The 14-day policy took 1.2, 2.5 and 28.8 ms median for 0, 10 and 150
recent unrecorded copies in one folder. All 21 passes per case finished.
The probe excludes workbook rehashing and Excel startup. A per-pass
ledger lookup skips recent copies without a recorded digest. Deletion
always rechecks the history under lock.

Formatting, Clippy, 148 Rust tests and the offline Explorer build,
bootstrap, registration and UI tests passed on Windows. The permissions
fixture used the actual sandbox account name.

On 2026-12-27, five local retention checks passed with desktop Excel
16.0 build 20625 and disposable .xlsx files in `.tmp/retention-live-1227/`.
The temporary C# harness used the local debug CLI, launcher and ExcelSession
with session diagnostics redirected to the test folder. Each edit used a
fresh instance with PERSONAL loaded. The original bytes stayed intact.

- Closing unchanged left no staging folder for the run and no new version.
- Workbook.SaveAs kept both the earlier staged draft and a distinct
  external save. Neither was published into the series.
- F12 sent to the test window triggered the real checkpoint prompt.
  Closing after one checkpoint published exactly once. Saving a later
  edit and closing published twice. Both left staging empty. The first
  harness missed the nested button. Both cases passed after selecting
  the dialog's default button.
- After Excel saved a change, the harness deliberately sent a stale
  `unchanged` to the broker. It returned `staging_unverified`, retained
  the changed draft and reported one unpublished edit in `status`.

Independent checks matched saved A1 values and recorded SHA-256 digests.
The harness closed its blank test windows and all test Excel processes
exited. This checked the local binaries, not shell installation or the
native Save As picker. Scanner contention and naturally occurring late
save timing remain unverified.

### Scan depth (implemented locally, unreleased)

`audit` and `cleanup` accept `--max-depth N|unlimited`. The default stays
at 12, the root is depth zero and the hook is unchanged. Preview and
apply share the same traversal. Formatting, Clippy and 150 Rust tests
passed on Windows, including depth boundaries and excluded folders.
Read-only scans confirmed that removing the limit cleared a depth warning.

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
