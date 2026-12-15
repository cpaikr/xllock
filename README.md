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

**From 0.2.0 (unreleased)**, every `xllock run` requires a one-line
`--message` describing the intended edit. Add it to existing scripts
when upgrading. Keep client names and sensitive figures out of messages.

```powershell
xllock run --series Lead_261210_1600.xlsx --expect-base Lead_261210_1600.xlsx `
  --holder "session A" --message "Update WACC inputs and sensitivity tables" `
  -- pwsh -File .\edit.ps1
```

Waiting writers can see the message in `status` and `locked` errors.
The ledger retains it with the outcome. On `base_moved`, review
`error.details.publications` for intervening writers' plans and check
the new base before retrying. The lock still covers the whole series.

A version saved without `xllock run` is still noticed. `xllock audit` lists,
for every series under a folder that xllock has written to, the versions
saved outside it, by name only. `xllock hook` is the same check built for a
hook that runs after every shell command in an agent session: it prints
nothing when all is well and reports each new stray version once, on
stderr with exit status 2, so the session that saved it can redo the write.

Status: `xllock run` and `xllock status` are implemented for Windows x64
(milestone M1), `xllock audit` and `xllock hook` are new in 0.1.2, and
`xllock upgrade` replaces an installation with a newer release. The agent skill is in [skills/xllock](skills/xllock), and the
current release is v0.1.2 ([Install](#install)).
`xllock --help` is the command reference. [PLAN.md](PLAN.md) owns the decisions,
milestones, and next action. [ARCHITECTURE.md](ARCHITECTURE.md) describes
the design as built.

## Install

Windows x64 only. Releases are on the
[GitHub Releases](https://github.com/cpaikr/xllock/releases) page and need no
login or Excel. Each holds `xllock-<version>-win32-x64.tar.gz` (`xllock.exe`
and `LICENSE.md`), `SHA256SUMS`, `install.ps1`, and `release-manifest.json`.
In PowerShell, in an empty folder:

```powershell
$base = "https://github.com/cpaikr/xllock/releases/latest/download"
$version = (Invoke-RestMethod "$base/release-manifest.json" -UseBasicParsing).version
$archive = "xllock-$version-win32-x64.tar.gz"
foreach ($name in $archive, "SHA256SUMS", "install.ps1") {
  Invoke-WebRequest "$base/$name" -OutFile $name -UseBasicParsing
}
powershell -NoProfile -ExecutionPolicy Bypass -File .\install.ps1 `
  -Archive ".\$archive" -Checksums ".\SHA256SUMS"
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
powershell -NoProfile -ExecutionPolicy Bypass -File .\verify-windows-install.ps1 `
  -ExpectedVersion $version
```

Release binaries are not code-signed.

## Upgrade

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
