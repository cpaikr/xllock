# xllock

Lets several agent sessions and one person work on the same versioned Excel
workbook without losing each other's changes.

A workbook that is versioned by saving a new `_YYMMDD_HHMM` file forks as soon
as two writers start from the same version. `xllock run` gives one writer at a
time the newest version and a place to save the next one, and refuses to
start while the person has the workbook open in Excel.

It never parses, modifies, or deletes a workbook. The command it runs does
the editing, with Excel or a file library; xllock moves the finished file
into place under the next version's name.

Status: `xllock run` and `xllock status` are implemented for Windows x64
(milestone M1); the consumer skill and releases are next. `xllock --help`
is the command reference. [PLAN.md](PLAN.md) owns the decisions,
milestones, and next action. [ARCHITECTURE.md](ARCHITECTURE.md) describes
the design as built.
