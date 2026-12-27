# xllock

Lets several agent sessions and one person work on the same versioned Excel
workbook without losing each other's changes.

A workbook that is versioned by saving a new `_YYMMDD_HHMM` file forks as soon
as two writers start from the same version. `xllock run` gives one writer at a
time the newest version and a place to save the next one, and refuses to
start while the person has a series member open for editing in Excel.

The CLI never parses or edits workbook contents or deletes a series
member. [Staging copies can expire after 14 days](#staging-cleanup).
The command it runs does
the editing, with Excel or a file library; xllock moves the finished file
into place under the next version's name.

**From 0.2.0**, every `xllock run` requires a one-line
`--message` describing the intended edit. Add it to existing scripts
when upgrading. Keep client names and sensitive figures out of messages.

```powershell
$file = 'Lead_261210_1600.xlsx'
$s = (xllock status --series $file | ConvertFrom-Json).result
# Read and plan from $s.base with these bytes before running the edit.
xllock run --series $file --expect-base $s.base `
  --expect-base-sha256 $s.baseSha256 `
  --holder "session A" --message "Update WACC inputs and sensitivity tables" `
  -- pwsh -File .\edit.ps1
```

Waiting writers can see the message in `status` and `locked` errors.
The ledger retains it with the outcome. On `base_moved`, review
`error.details.publications` for intervening writers' plans and check
the new base before retrying. The lock still covers the whole series.

`xllock audit` lists newer versions saved outside xllock, by name only,
for each managed series under a folder. `xllock hook` is the same check for a
hook that runs after every shell command in an agent session: it prints
nothing when all is well and reports each new stray version once, on
stderr with exit status 2, so the session that saved it can redo the write.

Both `audit` and `cleanup` scan 12 levels below the root by default.
Use `--max-depth 0` for the root alone, `--max-depth 20` for 20 levels,
or `--max-depth unlimited` for every eligible subfolder. The hook keeps
its existing limits.

**0.3.0** asks how to group different suffixes before selecting a base.
Update the Windows CLI, [Explorer companion](#edit-from-explorer) and
[agent skill](skills/xllock) together. A 0.2.x CLI ignores saved grouping
decisions and can select a different workbook when used on its own.
Live editing indicators, activity and wait notifications arrived in 0.2.6.
Version 0.2.1 introduced Explorer editing,
manual priority, a final publication check and same-name edit detection.
Use the matching [agent skill](skills/xllock) and update **all** writers.
Older versions cannot yield to a waiting person.
[Install](#install) downloads the latest published CLI.
`xllock --help` is the command reference. [PLAN.md](PLAN.md) owns the decisions,
milestones, and next action. [ARCHITECTURE.md](ARCHITECTURE.md) describes
the design as built.

## Staging cleanup

**Copy any draft you need to keep outside `.xllock/` promptly.** xllock
can permanently delete inactive working copies after 14 days, even if
they contain unique changes. This includes failed saves, intermediate
Save As drafts and identifiable copies from older releases. Published
versions never expire.

Successful edits and confirmed unchanged Explorer closes check the local
workbook folder. No scheduled task is required. The 14 days start from
the latest of run folder creation, file creation, last write and any
recorded finish. Each folder also gets 14 days from its first automatic
maintenance or `cleanup --apply` under this policy before age-based
deletion starts. xllock can remove
verified duplicates immediately when it confirms an independent copy
in the same series and no recovery protection applies.

Review reminders begin after seven days. For unresolved Explorer edits,
xllock also gives at least seven days after issuing a `staging_expiry`
warning to the caller. Check the recovery path promptly. An idle folder
may go unchecked until the next edit, so other expired drafts can
disappear on that first pass.

```powershell
xllock cleanup --root . --pretty
xllock cleanup --root . --max-depth unlimited --pretty
xllock cleanup --root . --apply --pretty
```

The first two commands preview the tree at different depths. The third
rescans at the default depth and permanently removes eligible copies.
Use the same depth for preview and apply to cover the same folders.
Apply does not use a saved preview.
Review the paths and reasons in `result.items`. A partial scan reports
`incomplete`. Empty directories without a known owner stay untouched.

Preview and `status` are read-only. Neither starts the grace period.
Check `result.staging` in `status` for the selected series. Active,
open or inaccessible copies stay in place until a later safe check.

## When names differ after the timestamp

For new exports put the identifying text first, for example
`Lead_A_261210_1600.xlsx` and `Lead_B_261210_1600.xlsx`. Existing files
can keep their names. When `Lead_261210_1600_A.xlsx` and
`Lead_261210_1600_B.xlsx` appear together, xllock asks whether they are
separate workbooks. This also applies when the timestamps differ or
one file has no suffix.

- **별개 파일로 관리** gives each suffix its own latest version, writer
  lock and queue. Future suffixes get independent groups automatically.
- **같은 파일의 버전으로 관리** treats the listed suffixes as one history.
  The highest timestamp wins, with filename order breaking ties.
  A new suffix requires another decision.
- **선택한 파일 읽기 전용** opens just the selected file without saving
  a decision. **취소** closes the prompt.

The choice applies to that folder, prefix and extension in Explorer and
the CLI. Change it via **xllock 작업 현황 > 버전 그룹 설정** when no one
is editing or queued. No workbook gets renamed or combined.

```powershell
$file = 'Lead_261210_1600_A.xlsx'
$group = (xllock series show --series $file | ConvertFrom-Json).result
$group.members
# After confirming that these are independent workbooks
xllock series split --by suffix --series $file --expect-revision $group.revision
xllock status --series $file
```

For versions of one workbook, use `xllock series join --series $file
--expect-revision $group.revision` with a fresh review of the list.
`series_ambiguous` blocks automatic selection, including `run --base`.
On `series_changed` inspect the new list before retrying.

## Edit from Explorer

1. Download **[xllock-explorer.exe](https://github.com/cpaikr/xllock/releases/latest/download/xllock-explorer.exe)**
   on Windows x64. This one file includes the CLI. Use desktop Excel and
   trusted local workbooks. Release binaries are unsigned.
2. Double-click the download and confirm the installation folder. Setup
   runs offline for the current user and opens **xllock 설정**. You can
   delete the download after closing settings. No terminal, extraction
   or administrator rights are needed.
3. Choose the settings you want and click **적용**.

- **탐색기에 ‘xllock으로 편집’과 ‘xllock 작업 현황’ 추가** adds two right-click
  commands for .xlsx, .xlsm and .xlsb (look under **Show more options**).
  Choose **xllock으로 편집** on any stamped version to edit the latest.
  Choose **xllock 작업 현황** to see the latest filename, current working
  name, elapsed time, editor and waiting tasks without opening Excel.
  Neither command changes double-click. On an existing installation with
  the edit menu, reopen setup and click **적용** to add the activity menu.
- **편집 중 다른 작업이 대기를 시작하면 잠시 알림 표시** is on by default.
  While you edit, a new waiting request can briefly show its label and
  message without taking focus. Clear this option for quiet editing.
- **탐색기에 ‘xllock으로 둘러보기’ 추가** adds a separate
  right-click command. It opens the exact local workbook read-only, even
  if another version is newer or the file has no timestamp. It requests
  no turn, creates no version and leaves double-click unchanged. The view
  stays on the file you selected. Another writer can edit the latest
  version and publish a new one while you read. During initial loading,
  file access can briefly conflict with a writer's checks.
  To make changes, start **xllock으로 편집** on the series and review the
  latest copy. Avoid saving over a version from the viewing window.
- **Windows 기본 앱 목록에 xllock 등록** makes xllock available in
  [Windows Default Apps](https://learn.microsoft.com/en-us/windows/apps/develop/launch/launch-default-apps-settings).
  Click **Windows 기본 앱 열기** and choose xllock for each desired extension.
  This applies to every file with that extension for your Windows account.
  The gold padlock on the workbook icon identifies
  xllock as the default app. It does not indicate an active edit lock.
  Double-clicking an unstamped local workbook opens it normally in Excel
  without locking or versioning. For an older stamped file, choose
  **최신본 편집** or **선택한 파일 읽기 전용** to inspect that exact version.
  The launcher rejects network paths, owner files and internal staging
  paths. Keep Excel as the default if you need to open network files.

From 0.3.1, open the classic right-click menu and press **X** to edit, **L** to
browse or **K** to check activity. Only enabled commands appear. Other
shell extensions can share a letter. After updating an older installation,
click **적용** in settings to refresh existing menu labels.

To change settings, run `xllock-explorer.exe` again. The default location
is `%LOCALAPPDATA%\xllock\bin`. Setup reuses a registered installation,
or an existing managed CLI in the default folder or
`%USERPROFILE%\.local\bin`. For a custom, unregistered CLI installation,
use the [PowerShell installer](#install) with the same `-BinDirectory`.

To remove an option, reopen the launcher, clear the box and apply.
If CLI validation fails, use the offered removal-only settings.
Switch any defaults back to Excel in Windows first. Remove all options
before moving or deleting the launcher.

1. The launcher shows the selection, the resolved latest and the working
   name. It refuses ambiguous edits.
2. If a writer is active, **편집 대기** (Enter) lets it finish, then opens
   the latest automatically ahead of other participating writers.
   **읽기 전용 열기** releases the request and opens a read-only view of
   the current disk version. For double-click, the read-only choice opens
   the exact selection. Either view can go out of date. **취소** or closing
   the waiting dialog releases the request. A duplicate request is refused.
3. Edit in the new desktop Excel instance. **Save with Ctrl+S and close
   that workbook**. You are editing a private copy under
   `.xllock/staging/`. Closing publishes your last saved bytes as a new
   timestamped version. No save means no new version. Closing without
   saving further edits keeps the last save. Leave the launcher running.
   A changed file saved with **Save As** belongs at the chosen destination.
   It becomes the next base only if it is the newest eligible series member.
   Never overwrite an existing version. Use Ctrl+S for normal handoff.

From 0.3.2, to keep a version **without closing**, press **F12** (or File > Save As >
Save) in the editing window. Instead of Excel's dialog, xllock asks:

- **새 버전으로 남기고 계속 편집** saves the working copy, publishes it as the
  next timestamped version after the usual checks and shows a short notice
  with its name. Keep editing in the same window; undo and your position
  stay. Your turn is kept throughout, so no agent writes in between.
  With nothing changed since the last version, no version is made.
- **다른 이름으로 저장** opens Excel's own Save As dialog, as before.
- **취소** does nothing.

Closing later publishes a final version only if you saved changes after
the last kept version. Excel's title bar keeps the working name it opened
with; the notice and the folder show the real version names. If xllock
refuses to keep a version (for example, a version was changed outside
xllock or another program has one open), nothing is published, the copy
it tried stays in `.xllock/staging/` and you can keep editing. Ctrl+S is
unchanged. Read-only views do not intercept Save As.

If a saved edit cannot be published when you close, the message shows
the temporary working copy in `.xllock/staging/`. Recover it before
[staging cleanup](#staging-cleanup) expires it.
From 0.3.3 agents working on the series are also told about it until one of
them includes it, you decline it, or the working copy is deleted.

Since Explorer **0.2.5**, a normal save and close finishes
silently. Closing after Save As shows a three-second notice in the lower
right without taking focus. Warnings and errors still require acknowledgment.

For stamped files the launcher disables automatic link updates and requests
macro disabling on open. Excel 4.0 macros may still prompt.
Starting with 0.2.3, writable Explorer sessions also open
`PERSONAL.xlsb` from Excel's startup folder hidden and read-only under
your Excel macro policy. Workbook events are suppressed during that open.
Edit your personal macros separately in ordinary Excel. Read-only views
skip this step.
Workbooks relying on relative paths, links, macros or a particular filename
need special care because the working folder and name change. Use one
machine and local storage. Cloud sync and shared folders are unsupported.

If Excel rejects an open request (`0x80010001`), start Excel from the
Start menu and check for a prompt or the
[Document Recovery pane](https://support.microsoft.com/en-us/office/collab-files/recover-your-microsoft-365-files).
Save any needed recovery copies under separate names outside the series
and compare them with the latest version before resuming work. Avoid
ending Excel in Task Manager. Other workbooks may have unsaved changes.

If the failure is `0x800A03EC` while opening a file, the workbook may be
malformed, for example after a tool edited its XML directly. Open it in
Excel yourself: the latest version if you were editing, or the file you
were viewing read-only. If Excel refuses it too, repair or regenerate it and
save the result as the next version. Retrying through xllock cannot help.

Starting with 0.2.4, Explorer retries rejected calls for up to ten
seconds from the first rejection. If opening still fails, the dialog
identifies the failed step, error code and retry count. The launcher
keeps the latest failure with its timestamp in
`%LOCALAPPDATA%\xllock\excel-open-error.log` when writable. It omits
workbook names, paths and Excel's message text.

To identify an Excel process that stays open, Explorer records its process
ID and creation time when it starts a fresh editing or read-only session.
It keeps up to 128 recent [session snapshots](ARCHITECTURE.md#excel-session-diagnostics)
in `%LOCALAPPDATA%\xllock\excel-sessions\` when writable. These local records
omit workbook names, paths and error messages. A confirmed close applies
only to the tracked workbook. Other workbooks in that Excel instance may
still have unsaved changes. Missing records leave the origin unknown.

If publication fails, **keep the working copy**. Find it by its reported
path, `status`'s `staged` list or **xllock 작업 현황 > 작업 사본 폴더 열기**.
The folder contains copies for all series there. Compare the relevant
copy with the latest version and decide
which edits to carry forward. For safety, the launcher also leaves
unpublished copies after a failed launch or Save As. A staged path alone does not mean edits were saved.
After a crash, save any surviving Excel
window's work separately and compare it before continuing. No automatic
merge or recovery publication occurs. Releasing a lock lets active agents
retry. It cannot restart a finished session.

Opening directly in Excel bypasses the queue, including double-click
when Excel is the default. Before publishing, xllock blocks
on open members, a changed base or unexpected series changes. A detected
conflict returns `base_modified` or `publish_failed` with the saved path.
Advisory locking cannot prevent an outside save after the final check.
Name-only audit cannot detect an in-place save. Agents must reread after
waiting, even if the filename is unchanged, and replan against those bytes.

### While someone edits

When you edit `Lead_261210_1600.xlsx` at 16:15, Excel can show
`Lead_261210_1615.xlsx`. The folder still holds the 16:00 version and a
temporary `Lead_261210_1615 [편집중 - 사용자].txt` indicator. Ctrl+S saves
the private copy. Closing publishes a changed copy after validation.
The indicator normally disappears even after cancellation or a crash.
Another open handle may delay removal. A naming conflict or folder
permissions can prevent the indicator from appearing. Check **xllock 작업
현황** for live xllock activity. Direct Excel opens bypass this tracking.

For agents the indicator shows **Codex**, **Claude** or **CLI** from
the beginning of the holder label. Detailed labels and messages appear
in the activity window and notifications. Omit confidential information.
To wait for a turn from an active session:

```powershell
xllock activity --series $file
xllock wait --series $file --holder "Claude Code" `
  --message "Update forecasts" --timeout 3600
```

`wait` checks the writer lock and Explorer priority. It returns the
latest name when free or `locked` on timeout. Check the exit code, run
`status` again and read the current base before planning. Neither the
notification nor a successful wait reserves the next turn. Waiting
`run` commands also appear in the list. Short waits may end between
refreshes. People have priority and agents can acquire in any order.

## Install

For Explorer, use the [single download](#edit-from-explorer). Setup
leaves PATH alone. Agents can use the installed CLI by its full path or
add the installation folder to PATH as described below.

### PowerShell installation

Windows x64 only. Releases are on the
[GitHub Releases](https://github.com/cpaikr/xllock/releases) page and need no
login or Excel. Each holds `xllock-<version>-win32-x64.tar.gz` (`xllock.exe`
and `LICENSE.md`), `SHA256SUMS`, `install.ps1`, `xllock-explorer.exe` and
`release-manifest.json`.
In PowerShell, in an empty folder:

```powershell
$base = "https://github.com/cpaikr/xllock/releases/latest/download"
$manifest = Invoke-RestMethod "$base/release-manifest.json" -UseBasicParsing
$version = $manifest.version
$archive = "xllock-$version-win32-x64.tar.gz"
foreach ($name in $archive, "SHA256SUMS", "install.ps1") {
  Invoke-WebRequest "$base/$name" -OutFile $name -UseBasicParsing
}
powershell -NoProfile -ExecutionPolicy Bypass -File .\install.ps1 `
  -Archive ".\$archive" -Checksums ".\SHA256SUMS"
```

To include or refresh Explorer support in a scripted installation, run
these commands in the same folder after closing xllock edits and views.
The installer verifies
the separate launcher checksum and installs it beside the CLI. It leaves
Windows settings unchanged. Open the launcher to [configure it](#edit-from-explorer).

```powershell
$release = "https://github.com/cpaikr/xllock/releases/download/v$version"
Invoke-WebRequest "$release/xllock-explorer.exe" `
  -OutFile xllock-explorer.exe -UseBasicParsing
powershell -NoProfile -ExecutionPolicy Bypass -File .\install.ps1 `
  -Archive ".\$archive" -Checksums ".\SHA256SUMS" -Explorer
```

The installer is unsigned, so it is started with `-ExecutionPolicy Bypass`
for that one process; a policy set by Group Policy still applies.

The installer accepts only the archive of its own release. It checks the
SHA-256 and that the archive holds one `xllock.exe` and one `LICENSE.md`,
and otherwise only plain top-level regular files that are not executables
(listed with the Windows-provided `tar`). It extracts only `xllock.exe`, runs
the new
`xllock.exe --version`, and only then replaces an existing installation. It
then writes `.xllock-receipt.json` beside the executable; keep it there, as
`xllock upgrade` manages only an installation with a matching receipt.
Running the installer again repairs or replaces an installation.

It installs to `%LOCALAPPDATA%\xllock\bin` (choose another folder with
`-BinDirectory`) and does not change `PATH`. To add the folder to the user
`PATH`, run this and open a new terminal:

```powershell
$bin = "$env:LOCALAPPDATA\xllock\bin"
$userPath = [Environment]::GetEnvironmentVariable("Path", "User")
$entries = @("$userPath" -split ";" | Where-Object { $_ })
if ($entries -notcontains $bin) {
  $newPath = ($entries + $bin) -join ";"
  [Environment]::SetEnvironmentVariable("Path", $newPath, "User")
}
```

A shell started by a packaged desktop app, including most agent apps, can
have `%LOCALAPPDATA%` redirected to storage only that app sees. The installer
refuses such a folder; run it from an independently started PowerShell, or
pass `-BinDirectory "$env:USERPROFILE\.local\bin"`.
[`scripts/verify-windows-install.ps1`](scripts/verify-windows-install.ps1)
checks from a process outside the calling app that the executable and
`PATH` are visible. It is not a release asset; without a checkout, download
it first:

```powershell
$verify = "https://raw.githubusercontent.com/cpaikr/xllock/main/scripts/verify-windows-install.ps1"
Invoke-WebRequest $verify -OutFile verify-windows-install.ps1 -UseBasicParsing
powershell -NoProfile -ExecutionPolicy Bypass `
  -File .\verify-windows-install.ps1 -ExpectedVersion $version
```

Release binaries are not code-signed.

## Upgrade

Close xllock edits and views and run the [latest Explorer download](#edit-from-explorer)
to update a managed pair in place. The menu and Default Apps registration
keep their existing paths. Launching the installed GUI again can repair a
missing CLI from its embedded copy. Setup preserves newer versions and
refuses to replace a mismatched CLI or invalid receipt. Inspect the files
before using the PowerShell installer to repair a damaged installation.
`xllock upgrade` manages only `xllock.exe` and its receipt.
Check `xllock --version` from each agent's environment. A launcher paired
with a newer CLI cannot change an older executable found on an agent's PATH.

```powershell
xllock upgrade --check
xllock upgrade
```

`xllock upgrade --check` fetches the latest release's
`release-manifest.json` and reports whether a newer stable release exists
and whether it has a `win32-x64` archive; it downloads no archive and
changes nothing. `xllock upgrade` downloads that archive, checks it against
`release-manifest.json` and `SHA256SUMS`, requires it to hold one
`xllock.exe` and one `LICENSE.md` (other plain top-level files are ignored;
directories, links, and other executables are refused) and the new
executable to report the release version, then replaces `xllock.exe` and its
receipt. Both print one JSON document. If a step fails, the installation is
unchanged or restored, or `error.hint` names the move that remains.

`upgrade` is the only command that contacts the network (`github.com` and
GitHub's release asset host); no other command checks for releases,
so there is no setting to turn checks off. One upgrade runs per installation
at a time, holding `.xllock-upgrade.lock` beside the executable. The
replaced executable stays as `.xllock-old-<pid>.exe` until a later upgrade
removes it. An upgrade from a shell whose writes are redirected to private
storage is refused, as the installer refuses it. If an upgrade is killed
mid-replacement and `xllock.exe` is missing, rename that
`.xllock-old-<pid>.exe` back to `xllock.exe`, or reinstall.

An executable without a matching receipt, such as one copied by hand, is
left unchanged: `upgrade` fails with `unmanaged_installation` or
`upgrade_receipt_mismatch`. Install it once with the procedure above, which
writes the receipt.

## License

Elastic License 2.0. See [LICENSE.md](LICENSE.md).

## Release

Releases are cut by manually dispatching `.github/workflows/release.yml`
with an existing `vX.Y.Z` tag whose commit passed CI on `main`; a dispatch
without a tag is a build-only candidate run. Pushing a tag publishes
nothing, and published tags and assets are never replaced. The assets, the
commands, and recovery are in [docs/release.md](docs/release.md).
