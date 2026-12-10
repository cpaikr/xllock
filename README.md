# xllock

Lets several agent sessions and one person work on the same versioned Excel
workbook without losing each other's changes.

A workbook that is versioned by saving a new `_YYMMDD_HHMM` file forks as soon
as two writers start from the same version. `xllock run` gives one writer at a
time the newest version and the name to save next, and refuses to start while
the person has the workbook open in Excel.

It never opens, reads into, or writes a workbook itself. The command it runs
does the editing, with Excel or a file library.

Status: design only, nothing is implemented. [PLAN.md](PLAN.md) owns the
decisions, milestones, and next action. [ARCHITECTURE.md](ARCHITECTURE.md)
describes the target design.
