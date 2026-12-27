# Repository instructions

## Scope

- This repository owns the `xllock` CLI, which lets one writer at a time save
  the next version of a timestamp-versioned Excel workbook, and the `xllock`
  agent skill that drives it. The optional companion in `explorer/` owns
  offline per-user installation, Explorer settings, the GUI, copying to
  staging and opening a fresh Excel instance. Windows owns default choices.
  Never attach to or terminate an existing Excel instance.
- The CLI never starts Excel, never uses COM, and never parses or edits
  workbook contents. Never delete a series member. Only the staging cleanup
  in ARCHITECTURE.md may discard verified duplicates or expire inactive
  staging copies after 14 days. Honor upgrade grace and unpublished-edit
  warnings. Only `run` spawns an editing child. `activity` and `wait` never
  open workbooks. Coordination files stay under
  `.xllock/`. An admitted `run` or `manual` may also create one temporary
  `[편집중 - …].txt` indicator beside the series and move the finished
  output there from `.xllock/staging/`. Never replace existing files.
  Grouping decisions stay in `.xllock/` and apply to all callers.
  Indicators and waiters are informational. Only the locks govern admission.
- `audit` and `hook` only list folders and read publication and
  grouping ledgers. They never open or hash a workbook and never touch
  the network. `audit` writes nothing.
  `hook` writes one small cache file per root folder in the system temp
  folder (`%TEMP%\xllock\hook-<hash>.json`) and nothing else.
- `upgrade` is the one command that uses the network, and the only other
  one that writes outside `.xllock/`: it replaces xllock's own
  receipt-managed executable and receipt in the installation folder. It
  never touches a workbook.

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
  0/1/2. Keep its shape aligned with `../xldif`. `hook` is the documented
  exception, and its exit status and stderr paragraph are a surface of
  their own that harness hooks depend on.
- A fact about Excel or Windows file behavior is verified only after it has
  been observed. Until then it stays marked unverified in the plan or the
  architecture.
- Tests must not need Excel or the network: series members are placeholder
  files, the child is a test binary, and upgrade tests serve a fixture
  release from a loopback HTTP server through the debug-only
  `XLLOCK_FIXTURE_*` variables.
- Before pushing, run `cargo fmt --check`,
  `cargo clippy --all-targets -- -D warnings`, and `cargo test`. CI runs the
  same three plus the offline Explorer build and tests on Windows only,
  for same-repository owner, Renovate and Dependabot pull requests and
  owner pushes to `main`; the workspace does not build on other systems.

## Temporary artifacts

Store temporary outputs, logs, and other ephemeral work products under
`.tmp/`, using a task-specific subdirectory when practical.
