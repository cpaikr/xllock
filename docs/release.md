# Release

xllock ships a Windows x64 CLI and an optional Explorer launcher through
public GitHub Releases. This runbook owns the release assets, what a release run
certifies, and how a release is started, published, and recovered.
[PLAN.md](../PLAN.md) owns delivery status; [README](../README.md#install)
owns installation.

## Assets

A release `vX.Y.Z` holds exactly these files, built by
[`scripts/publish.ps1`](../scripts/publish.ps1) into
`target/publish/X.Y.Z/`:

| Asset | Content |
|---|---|
| `xllock-X.Y.Z-win32-x64.tar.gz` | `xllock.exe` and `LICENSE.md` |
| `install.ps1` | the versioned CLI installer with optional `-Explorer` |
| `xllock-explorer.exe` | standalone Windows GUI with the release CLI and license embedded |
| `SHA256SUMS` | one `<sha256>  <name>` line for each file above |
| `release-manifest.json` | version, tag, source commit, and the archive's target and digest |

The CLI installer and `xllock upgrade` reject a second executable in the
archive. Ship the self-installing GUI separately. The build embeds the
same CLI bytes as the archive. `install.ps1 -Explorer` also supports
scripted installation from beside the archive. Close xllock edits and
views before reinstalling. `upgrade` manages the CLI and receipt only.
Before moving the launcher, switch defaults back to Excel and remove all
Explorer options with the old copy. The test
child and launcher tests are never shipped.

## What a release run certifies

Every run of the **Release** workflow, candidate or tagged:

1. runs the CI checks (`cargo fmt --check`,
   `cargo clippy --locked --all-targets -- -D warnings`, `cargo test --locked`
   and the Explorer build, standalone setup, registration and UI tests)
   on the source commit by calling `ci.yml`;
2. reads the version from `Cargo.toml` and, for a tagged run, requires the
   tag to equal `v<version>`;
3. runs `scripts/publish.ps1 <version>` on Blacksmith's Windows Server 2025
   runner, which builds the CLI and launcher, packs the bundle, installs the archive through the
   bundled installer, checks the separate launcher checksum and tests
   the installed CLI including compatibility with manual editing. The
   [standalone test](../explorer/tests/BootstrapTests.cs) loads the actual
   GUI asset from a renamed copy, checks its embedded workbook icon,
   exercises its installer in a scratch
   folder and compares the CLI with the archive installation;
4. checks the bundle with
   [`scripts/complete-github-release.ps1`](../scripts/complete-github-release.ps1)
   `-VerifyOnly`: the exact file inventory, the archive contents, the
   installer against source, every line of `SHA256SUMS`, and the manifest's
   version, tag, source commit, and archive digest;
5. uploads the bundle as the `xllock-release` workflow artifact, kept 14 days.

The build needs Windows x64 and the .NET Framework 4.x C# compiler in
`%WINDIR%\Microsoft.NET\Framework64\v4.0.30319`. The tests use a fake
registry and require no Excel installation. Release binaries are unsigned.

## Maintainer-controlled Actions

CI runs on owner pushes to `main`, manual dispatches and same-repository
pull requests by the owner, Renovate or Dependabot. For bot PRs, the bot
must also trigger the original run. Only the original bot or `sjunepark`
may rerun it. All other runs require `sjunepark` as both the original and
rerun actor. Release runs only by manual dispatch. Pushing a tag starts nothing.

Release evidence is a successful `CI` run on `main` for the exact source
commit, triggered by a push or a dispatch, started and last re-run by
`sjunepark`. The CI checks the Release workflow runs itself do not count:
they are listed under Release, not CI. Pull request runs do not count either:
they test a merge commit, and their branch is not `main`.

Only the final job, which publishes, has `contents: write`; the source
resolution job alone adds `actions: read` to read CI runs. Release runs share
one concurrency group with `cancel-in-progress: false`: a running release is
never cancelled by a later one, but a newer dispatch can supersede an older
run still waiting in the queue. Actions are pinned by commit SHA.

## Version preparation and authority

`[workspace.package] version` in `Cargo.toml` owns `X.Y.Z`; its source tag is
`vX.Y.Z`. Only stable `X.Y.Z` versions are released. While the version is
0.x, compatible features and fixes advance the patch number, and a break in
the process contract (the stdout document, `error.code` values, exit codes,
or command-line options) advances the minor number. Judge the actual
contract, not commit prefixes. A tag must name a `main` commit with CI
evidence. Do not move a tag, delete a published one, or reuse a version.
GitHub's generated notes are the release summary.

1. Dispatch a build-only candidate run of the branch to be released and
   review its `xllock-release` artifact:

   ```powershell
   gh workflow run release.yml --repo cpaikr/xllock --ref <branch>
   ```

   A candidate run builds and certifies the selected ref and creates no tag
   and no release. GitHub dispatches only workflows that exist on the
   default branch.

2. Change the version in `Cargo.toml` (and `Cargo.lock`), review it, and land
   it on `main`.
3. Wait for the push-triggered CI run on `main` to succeed, or dispatch one,
   and confirm it covers the exact commit:

   ```powershell
   gh workflow run ci.yml --repo cpaikr/xllock --ref main
   git fetch origin main --tags
   gh run list --repo cpaikr/xllock --workflow ci.yml --branch main `
     --commit (git rev-parse origin/main) --status success
   ```

4. Check that the tag is unused, then create and push only that tag:

   ```powershell
   $ErrorActionPreference = 'Stop'
   git fetch origin main --tags
   $sourceSha = git rev-parse origin/main
   $pattern = '^version = "([0-9]+\.[0-9]+\.[0-9]+)"$'
   $versions = @(git show "${sourceSha}:Cargo.toml" |
     Select-String -CaseSensitive $pattern)
   if ($versions.Count -ne 1) { throw 'Expected one workspace version.' }
   $sourceTag = "v$($versions[0].Matches[0].Groups[1].Value)"
   $remoteTag = git ls-remote --refs origin "refs/tags/$sourceTag"
   if ($LASTEXITCODE -ne 0) { throw 'Could not verify tag availability.' }
   if ($remoteTag) { throw "$sourceTag already exists." }
   git tag $sourceTag $sourceSha
   git push origin "refs/tags/$sourceTag"
   ```

   Tagging is an explicit release action, not part of ordinary
   implementation work.

5. Dispatch **Release** on `main` with the existing tag:

   ```powershell
   gh workflow run release.yml --repo cpaikr/xllock --ref main -f tag=$sourceTag
   ```

The workflow resolves the remote tag to its commit (peeling an annotated
tag), requires CI evidence for that commit, builds and certifies it, and
then publishes.

## Publication and recovery

The publishing job downloads the certified bundle, rechecks that the remote
tag still names the source commit, and runs `complete-github-release.ps1`.
The script validates the bundle again, then creates a draft release with
generated notes, uploads only the assets the draft lacks, downloads every
asset and compares exact bytes with the bundle, rechecks the tag, and
publishes the draft. It reads the published release back and downloads
every asset again before reporting success.

It never replaces an asset or a tag and never alters a published release.
GitHub's immutable releases setting was disabled when checked on 2026-12-14,
so this is enforced by the script, not by the repository; administrators
can still change releases by hand.

- A source or check failure needs a reviewed fix and a new version and tag.
  An infrastructure failure may be retried on unchanged source.
- An interrupted upload leaves a draft. Re-run the failed jobs to reuse the
  same bundle; existing assets must match byte for byte before missing ones
  are uploaded.
- If a rebuild differs from an existing draft, the script stops. Re-run with
  the original artifact, or prepare a new version; do not move the tag.
- A published release is verified without change. Missing, extra, or
  differing assets fail verification; a correction is a new version.
- A moved or deleted tag, an uncertain GitHub lookup, or a failed readback
  stops the run. Inspect the draft or release before retrying.

## Local validation

Build and certify a bundle, then check it as the workflow does:

```powershell
pwsh -NoProfile -File .\scripts\publish.ps1 0.2.5
pwsh -NoProfile -File .\scripts\complete-github-release.ps1 -VerifyOnly `
  -Directory target\publish\0.2.5 -Version 0.2.5 -Sha (git rev-parse HEAD)
```

Exercise the publisher on hand-made bundles and a fake `gh`, without
GitHub:

```powershell
pwsh -NoProfile -File .\scripts\complete-github-release.tests.ps1
```

The tests write only under `.tmp/complete-github-release-tests/`. They cover
a good bundle, a missing, extra, or tampered asset, a manifest of another
version or commit, a tag that does not match, and the GitHub flow: a new
release, an interrupted upload resumed without replacing assets, a
published release verified without change, differing remote bytes,
unexpected or missing published assets, an uncertain lookup, and a moved
tag.

## Windows validation records

CI certifies the archive on a GitHub-hosted runner. A record here is
evidence from a real installation of a published release: the Windows
version, the shell and install directory, how the installed file was found
by full path and through `PATH`, and the installed executable's SHA-256
against the archive and `SHA256SUMS`. A check from a process descended from
a packaged (MSIX) desktop app is not independent evidence, since such a
process can see redirected files other programs cannot.

- **v0.1.1, 2026-12-14, Windows 11 (10.0.26300) x64.** The published assets
  were downloaded with `gh release download`; both `SHA256SUMS` lines
  matched. The released `install.ps1` ran under Windows PowerShell 5.1 with
  `-BinDirectory` set to a scratch folder inside the repository, from a
  shell descended from a packaged desktop app, and wrote `xllock.exe` and
  `.xllock-receipt.json`. The installed executable reported `xllock 0.1.1`,
  and `xllock upgrade --check` accepted the receipt, read the real release
  over TLS, and reported v0.1.1 as current with a complete distribution.
  Limitations: `verify-windows-install.ps1` was not run, the folder was not
  on `PATH`, and no upgrade between two published versions exists to try.
- **v0.1.2, 2026-12-15, Windows 11 (10.0.26300) x64.** The v0.1.1
  installation in `%USERPROFILE%\.local\bin` reported v0.1.2 through
  `xllock upgrade --check`; receipt-managed `xllock upgrade` then replaced
  `xllock.exe` in place from a shell descended from a packaged desktop app,
  rewrote `.xllock-receipt.json` for v0.1.2, and a second check reported no
  update. This is the first upgrade between two published versions. On an
  invented series the upgraded executable published a run whose ledger line
  carried `waitedMs`, `childMs` and `overheadMs`; `xllock hook` stayed
  silent when clean, reported a version saved outside xllock once with exit
  2, and was silent on the repeat; `xllock audit` listed the same file.
  Limitations: `verify-windows-install.ps1` was not run, and the hook was
  called by hand, not by a harness.
