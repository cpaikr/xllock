# Repository instructions

## Scope

- This repository owns the `xllock` CLI, which lets one writer at a time save
  the next version of a timestamp-versioned Excel workbook, and the `xllock`
  agent skill that drives it.
- xllock never starts Excel, never uses COM, and never parses, modifies, or
  deletes a workbook. It lists files, hashes them, holds a lock, runs a child
  command, and writes only under `.xllock/`. The one exception is moving the
  child's finished output from `.xllock/staging/` into the series folder,
  never over an existing file.

## Read first

- `PLAN.md` for decisions, the milestone in progress, open decisions, and the
  next action.
- `ARCHITECTURE.md` for boundaries, the `run` sequence, and the process
  contract, as implemented; keep its status line truthful.
- `README.md` for what the tool is.

## Confidentiality

- Real engagement workbooks, their file names, sheet names, and contents must
  never be committed or quoted in docs, tests, or commit messages. Examples
  use invented names such as `Lead_261210_1600.xlsx`.

## Working rules

- The process contract is a compatibility surface: one newline-terminated
  stdout document per invocation, stable `error.code` values, and exit codes
  0/1/2. Keep its shape aligned with `../xldif`.
- A fact about Excel or Windows file behavior is verified only after it has
  been observed. Until then it stays marked unverified in the plan or the
  architecture.
- Tests must not need Excel: series members are placeholder files and the
  child is a test binary.
- Before pushing, run `cargo fmt --check`,
  `cargo clippy --all-targets -- -D warnings`, and `cargo test`. CI runs the
  same three on Windows only, for the owner's pull requests and pushes to
  `main`; the workspace does not build on other systems.

## Temporary artifacts

Store temporary outputs, logs, and other ephemeral work products under
`.tmp/`, using a task-specific subdirectory when practical.
