# Install the xllock CLI on Windows x64.
# Use this installer, the archive, and SHA256SUMS from the same release: the
# installer accepts only its own release's archive.
#
# This is a template: scripts/publish.ps1 writes the release version into
# $version below.
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string] $Archive,
    [Parameter(Mandatory)][string] $Checksums,
    [switch] $Explorer,
    [string] $BinDirectory = (Join-Path $env:LOCALAPPDATA 'xllock\bin')
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'

$version = '@@VERSION@@'
$target = 'win32-x64'
$archiveName = "xllock-$version-$target.tar.gz"
$executableName = 'xllock.exe'
$licenseName = 'LICENSE.md'
$receiptName = '.xllock-receipt.json'

if ([Environment]::OSVersion.Platform -ne 'Win32NT' -or
    [System.Runtime.InteropServices.RuntimeInformation]::OSArchitecture.ToString() -ne 'X64') {
    throw 'This installer requires Windows x64.'
}

if (-not ('XlLockInstallerNative' -as [type])) {
    Add-Type -TypeDefinition @'
using System;
using System.ComponentModel;
using System.IO;
using System.Runtime.InteropServices;
using System.Text;
using Microsoft.Win32.SafeHandles;

public static class XlLockInstallerNative
{
    [DllImport("kernel32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    private static extern uint GetFinalPathNameByHandle(
        SafeFileHandle hFile,
        StringBuilder lpszFilePath,
        uint cchFilePath,
        uint dwFlags);

    public static string GetFinalPath(string path)
    {
        using (var stream = new FileStream(path, FileMode.Open, FileAccess.Read,
            FileShare.ReadWrite | FileShare.Delete))
        {
            var capacity = 512;
            while (true)
            {
                var buffer = new StringBuilder(capacity);
                var length = GetFinalPathNameByHandle(stream.SafeFileHandle, buffer,
                    (uint)buffer.Capacity, 0);
                if (length == 0)
                {
                    throw new Win32Exception(Marshal.GetLastWin32Error(),
                        "GetFinalPathNameByHandle failed.");
                }
                if (length < buffer.Capacity)
                {
                    return buffer.ToString();
                }
                capacity = checked((int)length + 1);
            }
        }
    }
}
'@
}

function ConvertTo-ComparableWindowsPath([string] $Path) {
    if ($Path.StartsWith('\\?\UNC\', [StringComparison]::OrdinalIgnoreCase)) {
        return '\\' + $Path.Substring(8)
    }
    if ($Path.StartsWith('\\?\', [StringComparison]::OrdinalIgnoreCase)) {
        return $Path.Substring(4)
    }
    return [IO.Path]::GetFullPath($Path)
}

# A shell started by a packaged (MSIX) desktop app, including an agent's shell,
# can have writes under AppData redirected to private storage that no other
# program sees. Installing there would report success for an executable the
# user's own terminal cannot find, so refuse it before changing anything.
function Assert-InstallationPathIsVisible([string] $Path) {
    $probe = Join-Path $Path ('.xllock-visibility-' + [Guid]::NewGuid().ToString('N'))
    try {
        [IO.File]::WriteAllText($probe, 'xllock installer visibility probe')
        try {
            $advertised = ConvertTo-ComparableWindowsPath $probe
            $physical = ConvertTo-ComparableWindowsPath (
                [XlLockInstallerNative]::GetFinalPath($probe))
        }
        catch {
            throw "Could not verify the physical installation path for '$Path': $($_.Exception.Message) Run this installer from an independently launched PowerShell session, or choose a local directory with -BinDirectory."
        }

        if (-not [string]::Equals($advertised, $physical, [StringComparison]::OrdinalIgnoreCase)) {
            throw @"
The selected installation directory resolves to a different physical path: it is redirected by the calling app, or reached through a junction, symbolic link, substituted or mapped drive, or short name.
Advertised path: $advertised
Physical path:   $physical
No existing installation was changed. Run this installer from an independently launched PowerShell session, or rerun it with -BinDirectory "$env:USERPROFILE\.local\bin" (or another non-redirected directory).
"@
        }
    }
    finally {
        Remove-Item -LiteralPath $probe -Force -ErrorAction SilentlyContinue
    }
}

# ProviderPath, not Path: on a UNC location Path carries a provider prefix
# that .NET file APIs reject.
$Archive = (Resolve-Path -LiteralPath $Archive).ProviderPath
if ([IO.Path]::GetFileName($Archive) -cne $archiveName) {
    throw "Expected $archiveName; use the archive and installer from the same release."
}

$checksumLines = @(Get-Content -LiteralPath $Checksums |
        Where-Object { $_ -cmatch ('^[0-9a-f]{64}  ' + [regex]::Escape($archiveName) + '$') })
if ($checksumLines.Count -ne 1) {
    throw "Missing or duplicate checksum for '$archiveName'."
}
$expectedHash = $checksumLines[0].Substring(0, 64)
if ((Get-FileHash -LiteralPath $Archive -Algorithm SHA256).Hash.ToLowerInvariant() -ne $expectedHash) {
    throw 'Archive checksum mismatch; the existing installation was not changed.'
}

# Use the Windows-provided tar: another tar earlier in PATH, such as Git's,
# can misread drive-letter paths.
$tar = Join-Path $env:SystemRoot 'System32\tar.exe'
if (-not (Test-Path -LiteralPath $tar -PathType Leaf)) {
    throw "This installer requires the Windows-provided tar at $tar."
}
# The archive holds one xllock.exe and one LICENSE.md. A later release may add
# other files, such as third-party notices, so other entries are accepted when
# each is a regular file with a plain top-level name that is not another
# executable; only xllock.exe is ever extracted. `xllock upgrade` applies the
# same rule.
$maxEntries = 16
$entryNames = @(& $tar -tzf $Archive)
if ($LASTEXITCODE -ne 0) {
    throw 'Could not list the archive contents.'
}
# Verbose lines start with the entry type: '-' for a regular file, 'h' for a
# hard link, 'l' for a symbolic link, 'd' for a directory.
$entryTypes = @(& $tar -tvzf $Archive)
if ($LASTEXITCODE -ne 0 -or $entryTypes.Count -ne $entryNames.Count -or $entryNames.Count -gt $maxEntries -or
    @($entryTypes | Where-Object { -not $_.StartsWith('-') }).Count -ne 0) {
    throw "The archive must hold at most $maxEntries entries, all regular files."
}
$seen = [Collections.Generic.HashSet[string]]::new([StringComparer]::OrdinalIgnoreCase)
foreach ($name in $entryNames) {
    # No path separator, drive or stream colon, control character, or
    # trailing dot or space (which Windows strips, so '.' and '..' too).
    if ($name -cnotmatch '^[^/\\:\x00-\x1f]+$' -or $name -match '[. ]$' -or -not $seen.Add($name) -or
        ($name -cne $executableName -and $name -cne $licenseName -and $name -match '\.exe$')) {
        throw "Unexpected archive entry '$name'; the archive must hold plain top-level files and no executable other than $executableName."
    }
}
if (-not ($entryNames -ccontains $executableName -and $entryNames -ccontains $licenseName)) {
    throw "The archive must contain $executableName and $licenseName."
}

$null = New-Item -ItemType Directory -Path $BinDirectory -Force
$BinDirectory = (Resolve-Path -LiteralPath $BinDirectory).ProviderPath
Assert-InstallationPathIsVisible $BinDirectory

$stage = Join-Path $BinDirectory ('.xllock-install-' + [Guid]::NewGuid().ToString('N'))
$null = New-Item -ItemType Directory -Path $stage
try {
    & $tar -xzf $Archive -C $stage $executableName
    if ($LASTEXITCODE -ne 0) {
        throw 'Archive extraction failed; the existing installation was not changed.'
    }
    $candidate = Join-Path $stage $executableName

    # The optional companion stays outside the single-executable archive.
    # Check the exact bytes to install before changing a working CLI.
    if ($Explorer) {
        $launcherName = 'xllock-explorer.exe'
        $launcher = Join-Path $stage $launcherName
        $launcherPath = Join-Path $BinDirectory $launcherName
        Copy-Item -LiteralPath (Join-Path (Split-Path -Parent $Archive) $launcherName) -Destination $launcher
        $listed = @(Get-Content -LiteralPath $Checksums | Where-Object { $_ -match '  xllock-explorer\.exe$' })
        $digest = (Get-FileHash -LiteralPath $launcher -Algorithm SHA256).Hash.ToLowerInvariant()
        if ($listed.Count -ne 1 -or $listed[0] -cne "$digest  $launcherName") {
            throw 'Missing, duplicate or mismatched Explorer checksum. No installation was changed.'
        }
        if ((Test-Path -LiteralPath $launcherPath) -and
            [Reflection.AssemblyName]::GetAssemblyName($launcherPath).Name -cne 'xllock-explorer') {
            throw "Refusing to replace an unrelated file at $launcherPath."
        }
    }

    # Check the candidate before it replaces a working installation.
    $reported = (& $candidate --version) -join ' '
    if ($LASTEXITCODE -ne 0 -or $reported -cne "xllock $version") {
        throw "The candidate reported '$reported' instead of 'xllock $version'; the existing installation was not changed."
    }

    # The receipt lets `xllock upgrade` manage exactly this executable.
    $destination = Join-Path $BinDirectory $executableName
    $receipt = [ordered]@{
        schemaVersion     = 1
        manager           = 'standalone'
        version           = $version
        target            = $target
        executable        = $destination
        releaseRepository = 'cpaikr/xllock'
        releaseTag        = "v$version"
        assetName         = $archiveName
        sha256            = (Get-FileHash -LiteralPath $candidate -Algorithm SHA256).Hash.ToLowerInvariant()
    }
    $stagedReceipt = Join-Path $stage 'receipt.json'
    [IO.File]::WriteAllText($stagedReceipt, ($receipt | ConvertTo-Json -Compress) + "`n",
        [Text.UTF8Encoding]::new($false))

    # The executable first, then its receipt: an interruption between the two
    # leaves a receipt that no longer matches, which `xllock upgrade` refuses
    # and a rerun of this installer repairs.
    if (Test-Path -LiteralPath $destination) {
        # PowerShell converts $null to an empty string for .NET string
        # parameters, which File.Replace rejects as a backup path.
        [IO.File]::Replace($candidate, $destination, [NullString]::Value)
    }
    else {
        [IO.File]::Move($candidate, $destination)
    }
    $receiptPath = Join-Path $BinDirectory $receiptName
    try {
        if (Test-Path -LiteralPath $receiptPath) {
            [IO.File]::Replace($stagedReceipt, $receiptPath, [NullString]::Value)
        }
        else {
            [IO.File]::Move($stagedReceipt, $receiptPath)
        }
    }
    catch {
        throw "xllock $version was installed, but its upgrade receipt could not be written; rerun the installer. $($_.Exception.Message)"
    }

    Write-Output "Installed xllock $version to $destination"
    if ($Explorer) {
        try {
            if (Test-Path -LiteralPath $launcherPath) {
                [IO.File]::Replace($launcher, $launcherPath, [NullString]::Value)
            }
            else {
                [IO.File]::Move($launcher, $launcherPath)
            }
        }
        catch {
            throw "The CLI is installed. Close workbooks opened through xllock and rerun to update the launcher. $($_.Exception.Message)"
        }
        Write-Output "Open $launcherPath to configure Explorer. No settings were changed."
    }
    Write-Output "Add $BinDirectory to the user PATH if needed; new terminals pick up a persistent PATH change."
}
finally {
    Remove-Item -LiteralPath $stage -Recurse -Force
}
