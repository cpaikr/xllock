# Install or recover the executable

Read the canonical
[installation guide](https://github.com/cpaikr/xllock/blob/main/README.md#install)
for release downloads, checksum verification, installation, `PATH`, and
upgrades. Installation facts live there so this package does not keep a
second recipe. Its raw text is at
<https://raw.githubusercontent.com/cpaikr/xllock/main/README.md>.

Releases are on the
[public GitHub Releases](https://github.com/cpaikr/xllock/releases) page and
need no login. Only Windows x64 is published; on another platform, report
that xllock is unavailable. If the guide or a release cannot be reached, or
no release is published yet, report that and ask the user for the release
files; do not build from source or invent another install command unasked.

When the user has authorized installation or an update, do it yourself with
the guide's commands. Keep the archive, `SHA256SUMS.txt`, and installer from
the same release. Reinstalling a newer release over the old one is the
upgrade.

A shell started by a packaged desktop app, including most agent apps, often
cannot install to the default folder: the installer refuses a redirected
`%LOCALAPPDATA%`. Use the guide's `-BinDirectory` alternative rather than
retrying the default.

Verify `xllock --version` first through the executable's full path, then by
command name. Your own shell can see files no other program sees, so run the
guide's `verify-windows-install.ps1` check rather than trusting your shell or
asking the user to open a terminal.

After verification, resume the original task. A failed `run` with an
`error.code` is not an installation problem.
