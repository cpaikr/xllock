# Architecture

**Target design. Nothing here is implemented yet.** When code lands, rewrite
each section in the present tense for what exists and move what is still
intended to [PLAN.md](PLAN.md). Facts marked *unverified* are checked in the
M0 spike before code depends on them.

## Boundaries

```text
skills/xllock ──(xllock …; JSON on stdout)──► crates/xllock-cli ──► crates/xllock
  when to call, what to do                     process contract      series, lock,
  with each refusal                            child process         ledger rules
```

- `crates/xllock` owns the rules and has no process I/O beyond the file
  system calls the rules need: which files form a series, which is newest,
  what the next name is, whether a member is open elsewhere, the lock,
  publishing the output, and the ledger.
- `crates/xllock-cli` parses arguments (clap derive), starts the child
  command, and owns stdout, stderr, and exit statuses.
- `skills/xllock` is the consumer skill. It does not restate the command
  reference; it says when a write must go through `xllock run` and how to act
  on each refusal.

Excel is outside all three. xllock never starts Excel, never talks COM, and
never parses a workbook. It reads a workbook's bytes only to hash them, and
the one thing it does to a workbook file is move the child's finished output
from the staging folder into the series folder. The child command edits the
workbook however it likes (a hidden Excel instance, openpyxl, anything). That
keeps xllock usable from any harness and independent of how a spreadsheet
skill builds content.

## Concepts

- **Series.** Every file in one folder that shares a name once the
  `_YYMMDD_HHMM` stamp before the extension is removed, such as
  `Lead_261210_1600.xlsx` and `Lead_261210_2042.xlsx`. The definition matches
  `xldif`'s `series` module. A series is named on the command line by the path
  of any one of its versions. Temporary and owner files (`~$…`) are never
  members.
- **Base.** The member with the highest stamp. The child reads it and must
  not change it; xllock hashes it before and after the child to check.
- **Output.** The next member's name: the base's name with the current local
  time as stamp, or the base's stamp plus one minute when that is not later
  than the base. Holding the lock is what reserves the name.
- **Staged output.** The path the child actually saves to: the output's file
  name inside a folder made for this run, `.xllock/staging/<run id>/`. It is
  on the same volume as the series, so publishing is a move, and it is not a
  series member, so a half-written file is never anyone's base.
- **Holder.** Whoever runs `xllock run` for the series. One at a time.

## `xllock run`

```text
xllock run --series <path of any version> [--expect-base <file>]
           [--wait <seconds>] [--holder <label>] [--base <file>]
           -- <command> [args…]
```

In order:

1. **Lock.** Take the series lock. If another holder has it, wait up to
   `--wait` (default 10 seconds), then fail with `locked` and name the
   holder. The default is short because agent harnesses kill a shell command
   after a timeout of their own, often two minutes; the caller retries
   instead of xllock waiting.
2. **Resolve.** List the series and pick the base, under the lock. The caller
   never chooses the base, except with `--base` to settle `ambiguous_latest`.
3. **Check the caller's expectation.** With `--expect-base`, if the resolved
   base is not that file, fail with `base_moved` and name the current base.
   A caller that planned its edit from a version it read earlier passes that
   version here, so an edit planned against one version is never applied to
   another without the caller re-reading. A child that computes its edit from
   `XLLOCK_BASE` at run time does not need the flag.
4. **Refuse while open.** If any member is open for editing in another
   program, fail with `open_elsewhere` and name the file. The test is a
   sharing violation when opening the member with no sharing. The owner file
   `~$<name>` beside the member is used only to report who has it open: an
   owner file left behind by a crashed Excel does not block a run.
   (*Unverified*: that the probe alone catches every edit-mode open; that a
   sync client or virus scanner holding the file briefly does not cause false
   refusals. A workbook opened read-only holds no handle and is not caught,
   which is intended because it locks nobody out.)
5. **Refuse an ambiguous latest.** If the base is byte-identical to an older
   member, it is a copy saved under a newer name, not the newest work. Fail
   with `ambiguous_latest` and list both; the caller asks the person and
   retries with `--base`.
6. **Run the child** with `XLLOCK_BASE`, `XLLOCK_OUTPUT` (the staged output
   path), and `XLLOCK_SERIES_DIR` in its environment. The child's stdout and
   stderr are both forwarded to xllock's stderr, so stdout stays one JSON
   document. The child runs inside a Windows Job Object that is closed when
   xllock exits, so a killed xllock takes the child and its descendants with
   it (*unverified*; see "What the lock does not cover" for Excel).
7. **Publish.** Only when the child exited zero, the base's hash is
   unchanged, and the staged output exists: move the staged output to the
   output name in the series folder, with a move that fails if the name is
   taken (*unverified*: an atomic no-replace move on Windows without
   `unsafe`). A child that exited zero without saving is not an error and
   publishes nothing. In every other case nothing is published, the staged
   file stays where it is, and the result gives its path.
8. **Record and release.** Append the outcome to the ledger, remove the
   holder record, and release the lock.

The lock is held by the `xllock run` process for exactly as long as the child
runs. There is no separate acquire and release: a caller that forgets to
release, times out, or is killed cannot leave the series locked, because the
operating system drops the lock with the process.

## Lock, holder, staging, and ledger files

All live in `.xllock/` inside the series folder, keyed by the series name.

- **Lock.** An exclusive operating-system file lock held on
  `.xllock/<series>.lock` (std `File::try_lock`, no `unsafe`; *unverified* on
  Windows for the wait loop). The file has no content.
- **Holder record.** `.xllock/<series>.holder.json`: label, pid, start time,
  base, and output, written after the lock is taken and removed before it is
  released. It is a separate file because a Windows file lock is mandatory:
  another process cannot read a locked file (*unverified*). A record whose
  lock is not held was left by a killed run and is ignored.
- **Staging.** `.xllock/staging/<run id>/`, one folder per run. xllock never
  deletes a staged workbook; `status` lists the ones failed runs left behind.
- **Ledger.** `.xllock/<series>.jsonl`, one line per finished run: time,
  holder, base, output, how the run ended, whether the output was published,
  and its SHA-256. A newest member that the ledger does not know was saved
  outside xllock, usually by the person; `run` and `status` report it as a
  notice and carry on, since a person saving a new version is normal.

The files sit beside the workbook, not under a per-user data directory,
because agent harnesses sandbox or virtualize those directories differently
and two harnesses would then not see the same lock.

## What the lock does not cover

- The lock is advisory. A writer that does not call xllock is not stopped;
  the next run reports the version it left behind.
- The person is not a lock holder. They can open or save a version while a
  child runs; the open-elsewhere check narrows that window but cannot close
  it, and the ledger notice is how the result shows up.
- A hidden Excel that the child starts over COM is launched by the system,
  not by the child, so the Job Object does not contain it (*unverified*). If
  xllock is killed, that Excel can outlive the lock. The caller's skill must
  start Excel so that it cannot outlive the script, and because the output is
  staged, anything such an Excel saves late is never published.
- The lock coordinates processes on one machine. A folder shared between
  machines is not covered, and a folder synced by a client such as OneDrive
  is an open decision in [PLAN.md](PLAN.md).

## `xllock status`

`xllock status --series <path of any version>` reports, without holding the
lock: the members and the base, the current holder if the lock is held,
members open elsewhere, the ambiguous-latest condition, staged outputs left
by failed runs, and the last ledger entries.

## Process contract

Follows the automation-facing contract used by `xldif` and `dsd`.

- One newline-terminated JSON document on stdout per invocation, with a
  success or failure discriminant, `metadata.contract`, and a typed result or
  `error`. Help and version are plain text. A bare invocation prints the root
  help with exit status 0.
- Exit statuses: 0 success, 1 valid execution that failed, 2 invalid
  invocation.
- Stable `error.code` values callers branch on:

  | Code | Meaning | What the caller does |
  | --- | --- | --- |
  | `locked` | Another holder kept the lock past `--wait` | Retry later; report who holds it |
  | `base_moved` | The base is not the `--expect-base` file | Compare the two versions, plan the edit again, retry |
  | `open_elsewhere` | A member is open for editing in another program | Finish other work, then ask the person once to save and close it |
  | `ambiguous_latest` | Newest member duplicates an older one | Ask which is current; retry with `--base` |
  | `no_series` | Path names no stamped workbook series | Fix the path |
  | `child_failed` | The child exited non-zero; its status is in the result | Read the child's output; nothing was published |
  | `base_modified` | The base's bytes changed while the child ran | Nothing was published; tell the person, the base may need restoring |
  | `publish_failed` | The staged output could not be moved into the series | Usually the child left it open or the name was taken; close it and retry |

- After `child_failed`, `base_modified`, or `publish_failed` the lock is
  already released and any staged output is left in place, with its path in
  the result. xllock never deletes a workbook.

## What stays in the caller's skill

- Starting Excel safely (a hidden instance that cannot outlive the script),
  opening the base read-only, saving to `XLLOCK_OUTPUT`, and closing the
  workbook before the script exits so the staged file can be moved.
- Passing `--expect-base` whenever the edit was planned from an earlier read.
- Not attaching to the person's own Excel for a shared series.
- Checks that depend on a workbook's content, such as a log sheet's row count.
