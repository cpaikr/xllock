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
  what the next name is, whether a member is open elsewhere, the lock, and the
  ledger.
- `crates/xllock-cli` parses arguments (clap derive), starts the child
  command, and owns stdout, stderr, and exit statuses.
- `skills/xllock` is the consumer skill. It does not restate the command
  reference; it says when a write must go through `xllock run` and how to act
  on each refusal.

Excel is outside all three. xllock never starts Excel, never talks COM, and
never parses a workbook. The child command edits the workbook however it likes
(a hidden Excel instance, openpyxl, anything). That keeps xllock usable from
any harness and independent of how a spreadsheet skill builds content.

## Concepts

- **Series.** Every file in one folder that shares a name once the
  `_YYMMDD_HHMM` stamp before the extension is removed, such as
  `Lead_261210_1600.xlsx` and `Lead_261210_2042.xlsx`. The definition matches
  `xldif`'s `series` module. A series is named on the command line by the path
  of any one of its versions. Temporary and owner files (`~$…`) are never
  members.
- **Base.** The member with the highest stamp. The child reads it and must
  not change it.
- **Output.** The name the child saves to: the base's name with the current
  local time as stamp, or the base's stamp plus one minute when that is not
  later than the base. xllock does not create the file; holding the lock is
  what reserves the name.
- **Holder.** Whoever runs `xllock run` for the series. One at a time.

## `xllock run`

```text
xllock run --series <path of any version> [--wait <seconds>] [--holder <label>]
           [--base <file>] -- <command> [args…]
```

In order:

1. **Lock.** Take the series lock. If another holder has it, wait up to
   `--wait` (default 120 seconds), then fail with `locked`.
2. **Resolve.** List the series and pick the base, under the lock. A caller
   never passes a base it remembered from earlier, except with `--base` to
   settle `ambiguous_latest`.
3. **Refuse while open.** If any member is open for editing in another
   program, fail with `open_elsewhere` and name the file. The check is an
   owner file `~$<name>` beside the member, or a sharing violation when
   opening the member with no sharing (*unverified*: owner-file naming for
   long names; a workbook opened read-only holds no handle and is not caught,
   which is intended because it locks nobody out).
4. **Refuse an ambiguous latest.** If the base is byte-identical to an older
   member, it is a copy saved under a newer name, not the newest work. Fail
   with `ambiguous_latest` and list both; the caller asks the person and
   retries with `--base`.
5. **Run the child** with `XLLOCK_BASE`, `XLLOCK_OUTPUT`, and
   `XLLOCK_SERIES_DIR` in its environment. The child's stdout and stderr are
   both forwarded to xllock's stderr, so stdout stays one JSON document.
6. **Record and release.** Append the outcome to the ledger and release the
   lock. The result reports whether the output file now exists; a child that
   decided not to save is not an error.

The lock is held by the `xllock run` process for exactly as long as the child
runs. There is no separate acquire and release: a caller that forgets to
release, times out, or is killed cannot leave the series locked, because the
operating system drops the lock with the process.

## Lock and ledger files

Both live in `.xllock/` inside the series folder, keyed by the series name.

- **Lock.** An exclusive operating-system file lock held on
  `.xllock/<series>.lock` (std `File::try_lock`, no `unsafe`; *unverified* on
  Windows for the wait loop and for reading the holder record while locked).
  The holder record (label, pid, start time, base, output) is kept where
  `status` can read it while the lock is held.
- **Ledger.** `.xllock/<series>.jsonl`, one line per finished run: time,
  holder, base, output, whether the output was created, and its SHA-256.
  A newest member that the ledger does not know was saved outside xllock,
  usually by the person; `run` and `status` report it as a notice and carry
  on, since a person saving a new version is normal.

The files sit beside the workbook, not under a per-user data directory,
because agent harnesses sandbox or virtualize those directories differently
and two harnesses would then not see the same lock.

The lock is advisory. A writer that does not call xllock is not stopped; the
next run reports the version it left behind. The lock coordinates processes on
one machine. A folder synced or shared between machines is not covered.

## `xllock status`

`xllock status --series <path of any version>` reports, without taking the
lock: the members and the base, the current holder if any, members open
elsewhere, the ambiguous-latest condition, and the last ledger entries.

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
  | `open_elsewhere` | A member is open for editing in another program | Finish other work, then ask the person once to save and close it |
  | `ambiguous_latest` | Newest member duplicates an older one | Ask which is current; retry with `--base` |
  | `no_series` | Path names no stamped workbook series | Fix the path |
  | `child_failed` | The child exited non-zero; its status is in the result | Read the child's output; the lock is already released |

- A child that fails after creating the output leaves that file in place and
  the result says so; xllock never deletes a workbook.

## What stays in the caller's skill

- Starting Excel safely (a hidden instance that cannot outlive the script),
  opening the base read-only, and saving to `XLLOCK_OUTPUT` without ever
  overwriting an existing file.
- Not attaching to the person's own Excel for a shared series.
- Checks that depend on a workbook's content, such as a log sheet's row count.
