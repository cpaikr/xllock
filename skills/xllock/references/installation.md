# Install or recover the executable

Read the canonical
[installation guide](https://github.com/cpaikr/xllock/blob/main/README.md#install)
for release downloads, checksum verification, installation, `PATH`, and
`xllock upgrade`. Installation facts live there so this package does not
keep a second recipe. Its raw text is at
<https://raw.githubusercontent.com/cpaikr/xllock/main/README.md>.

Releases are on the
[public GitHub Releases](https://github.com/cpaikr/xllock/releases) page and
need no login. Only Windows x64 is published; on another platform, report
that xllock is unavailable. If the guide or a release cannot be reached, or
no release is published yet, report that and ask the user for the release
files; do not build from source or invent another install command unasked.

When the user has authorized installation or an update, do it yourself with
the guide's commands. Keep the archive, `SHA256SUMS`, and installer from the
same release; the installer accepts only its own release's archive.

From 0.2.2 the optional Explorer download installs both programs offline.
For authorized scripted setup the installer also accepts `-Explorer`.
Follow the guide for removal. Windows users choose their own defaults.
Setup leaves PATH alone. If the CLI is missing from PATH, check the
managed pair in `%LOCALAPPDATA%\xllock\bin` or `%USERPROFILE%\.local\bin`
before reinstalling. Verify the CLI version and use its full path.

To update an installed xllock, run `xllock upgrade --check`; when
`result.updateAvailable` is true and the user has authorized the update, run
`xllock upgrade`. It is the only xllock command that uses the network.
`unmanaged_installation` or `upgrade_receipt_mismatch` means the executable
was not installed by the release installer or no longer matches its
receipt: reinstall with the guide's commands, which writes the receipt, and
upgrade from then on. `upgrade_locked` means another upgrade is running;
`upgrade_source_unavailable` means GitHub could not be reached, so retry
later. For `upgrade_recovery_required`, do the move in `error.hint` or
reinstall. Report any other upgrade failure and keep the installed version.

A shell started by a packaged desktop app, including most agent apps, often
cannot install to the default folder: the installer refuses a redirected
`%LOCALAPPDATA%`. Use the guide's `-BinDirectory` alternative rather than
retrying the default.

Verify `xllock --version` first through the executable's full path, then by
command name. Your own shell can see files no other program sees, so run the
guide's `verify-windows-install.ps1` check (from the repository, not a
release asset) rather than trusting your shell or asking the user to open a
terminal. An upgrade from such a shell is refused with `upgrade_failed`
naming redirection, and the installation is unchanged; as its `error.hint`
says, `xllock upgrade` must run from an independently started terminal, so
ask the user to run it there. Do not retry from your shell or install a
second copy in another directory.

After verification, resume the original task. A failed `run` with an
`error.code` is not an installation problem.
