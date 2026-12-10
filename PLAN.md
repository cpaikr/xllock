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
  names who has the workbook open, so one left by a crashed Excel does not
  block every run.
- **The holder record is its own file**, not the content of the lock file,
  which other processes cannot read while it is locked on Windows.
- **xllock checks that the base is unchanged**, by hashing it before and
  after the child, and refuses to publish with `base_modified` otherwise.

The design these decisions lead to is in [ARCHITECTURE.md](ARCHITECTURE.md).

## Milestones

### M0 - spike (next)

Prove the facts the design rests on, in a scratch script or a throwaway
binary, on Windows with desktop Excel:

- std `File::try_lock` gives mutual exclusion between two processes and is
  released when the holder is killed. Whether another process can read a
  locked file; the design assumes not and keeps the holder record separate.
- The sharing-violation probe catches every edit-mode open in Excel and does
  not itself disturb Excel. How Excel names the `~$` owner file, including
  long names and names with Korean characters and parentheses, and what is
  left after Excel crashes.
- A Job Object closed with xllock kills the child and its descendants when
  xllock is killed, and which dependency provides it (std has none). Whether
  an Excel started by the child over COM is inside the job, and what a
  script must do so that Excel cannot outlive it.
- A move that fails when the destination exists, atomic on one volume,
  without `unsafe`. What the move reports when the child's Excel still has
  the staged file open.
- Excel saves to a path under `.xllock/staging/` and the moved file opens
  normally under its final name.
- In a folder synced by OneDrive: whether the sync client's handles trip the
  probe, what it does with a locked `.xllock/` file, and how AutoSave changes
  Excel's own locking.
- A workbook opened read-only is not reported as open elsewhere.
- The child receives the environment variables and a path with spaces,
  parentheses, and Korean text intact when started from PowerShell and from
  Git Bash, and `--` separates the child command in both.
- Whether to take the stamp rule from the `xldif` crate as a dependency or
  restate it here with shared test cases.

Done when each fact is recorded here as verified or the design is changed.

### M1 - `run` and `status`

Workspace, rule crate, CLI crate, the process contract, and tests that run
two real processes against a temporary folder. No Excel is needed for the
tests: members are empty files and the child is a small test binary.

### M2 - consumer side

- `skills/xllock/SKILL.md`: when a write must go through `xllock run`, and
  what to do for each `error.code`.
- In the `excel` skill's source: route writes to a shared series through
  `xllock run`; for such a series replace "work in the user's session or ask
  them to close it" with asking only; make the hidden-Excel helper save to
  `XLLOCK_OUTPUT`, close the workbook before exiting, and refuse to save
  over an existing file instead of overwriting silently.
- Try it on one engagement, then add two lines to that engagement's
  instructions naming its shared workbooks.

### M3 - release

GitHub Releases with checksums and a PowerShell installer, following the
standalone CLI distribution practice. Windows x64 only until another target
is needed.

## Open decisions

- **Unstamped workbooks.** v0 handles stamped series only. Whether a file
  with a `_v3` suffix or no version at all gets a lock, and what its output
  name is, waits for a real case.
- **Synced folders.** Whether the engagement workbooks sit in a folder
  synced by OneDrive or SharePoint. If they do, the M0 results for that case
  decide whether xllock supports it, excludes `.xllock/` from sync, or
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
- **License.** Not chosen. `xldif` uses Elastic-2.0.

## Out of scope

- Merging two forked versions. `xldif` compares them; a person decides.
- Coordination across machines or over a synced folder.
- Stopping a writer that does not call xllock.
