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
(milestone M1). The agent skill is in [skills/xllock](skills/xllock), and the
release workflow is written but no release has been published yet.
`xllock --help` is the command reference. [PLAN.md](PLAN.md) owns the decisions,
milestones, and next action. [ARCHITECTURE.md](ARCHITECTURE.md) describes
the design as built.

## Install

Windows x64 only. Releases are on the
[GitHub Releases](https://github.com/cpaikr/xllock/releases) page and need no
login or Excel. In PowerShell, in an empty folder:

```powershell
$repo = "cpaikr/xllock"
$api = "https://api.github.com/repos/$repo/releases/latest"
$tag = (Invoke-RestMethod $api -UseBasicParsing).tag_name
$version = $tag.TrimStart("v")
$base = "https://github.com/$repo/releases/download/$tag"
$archive = "xllock-$version-win-x64.zip"
$files = $archive, "SHA256SUMS.txt", "install.ps1", "verify-windows-install.ps1"
foreach ($name in $files) {
  Invoke-WebRequest "$base/$name" -OutFile $name -UseBasicParsing
}
powershell -NoProfile -ExecutionPolicy Bypass -File .\install.ps1 `
  -Archive ".\$archive" -Checksums ".\SHA256SUMS.txt"
```

The scripts are unsigned, so they are started with `-ExecutionPolicy Bypass`
for that one process; a policy set by Group Policy still applies.

The installer checks the SHA-256 and the archive contents, runs the new
`xllock.exe --version`, and only then replaces an existing installation. Use
the archive, `SHA256SUMS.txt`, and installer from the same release. Running
it again with a newer release is the upgrade.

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
pass `-BinDirectory "$env:USERPROFILE\.local\bin"`. To check that the
executable and `PATH` are visible outside the calling app:

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File .\verify-windows-install.ps1 `
  -ExpectedVersion $version
```

Release binaries are not code-signed.

## Release

Pushing a `v<version>` tag runs `.github/workflows/release.yml`: the CI
checks, then `scripts/publish.ps1`, which fails unless the tag matches the
workspace version in `Cargo.toml`, builds `xllock.exe`, packs it alone into
`xllock-<version>-win-x64.zip` with `SHA256SUMS.txt` and the installers, and
installs and runs it through `scripts/test-artifact.ps1`. A version with a
`-` suffix is published as a pre-release. Published tags and assets are not
replaced; a correction is a new version. To build the same assets locally
into `target/publish/<version>/`:

```powershell
pwsh -NoProfile -File .\scripts\publish.ps1 0.1.0
```
