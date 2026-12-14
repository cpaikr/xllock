# Certify a release directory produced by publish.ps1: install the archive
# through the release installer, then run the installed executable against a
# series of placeholder files. Needs no Excel.
[CmdletBinding()]
param(
    [Parameter(Mandatory, Position = 0)]
    [string] $ReleaseDirectory,

    [Parameter(Mandatory, Position = 1)]
    [string] $Version
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'

$repositoryRoot = [System.IO.Path]::GetFullPath((Join-Path $PSScriptRoot '..'))
$ReleaseDirectory = (Resolve-Path -LiteralPath $ReleaseDirectory).ProviderPath
$archive = Join-Path $ReleaseDirectory "xllock-$Version-win-x64.zip"
$archiveName = [System.IO.Path]::GetFileName($archive)
$checksums = Join-Path $ReleaseDirectory 'SHA256SUMS.txt'
$executableName = 'xllock.exe'
# Run under the inbox Windows PowerShell 5.1: it is the host a user without
# PowerShell 7 has, and the stricter of the two.
$windowsPowerShell = Join-Path $env:SystemRoot 'System32\WindowsPowerShell\v1.0\powershell.exe'

function Invoke-Installer {
    param(
        [Parameter(Mandatory)] [string] $ChecksumPath,
        [Parameter(Mandatory)] [string] $BinDirectory
    )

    & $windowsPowerShell -NoProfile -ExecutionPolicy Bypass -File (Join-Path $ReleaseDirectory 'install.ps1') `
        -Archive $archive -Checksums $ChecksumPath -BinDirectory $BinDirectory | Write-Host
    if ($LASTEXITCODE -ne 0) {
        throw "install.ps1 failed with exit code $LASTEXITCODE."
    }
}

# Runs the installed xllock and returns its parsed stdout document.
function Invoke-XlLock {
    param(
        [Parameter(Mandatory)] [string] $Executable,
        [Parameter(Mandatory)] [int] $ExpectedExit,
        # An array, not remaining arguments: PowerShell would consume `--`
        # and bind the child's `-NoProfile` to this function.
        [Parameter(Mandatory)] [string[]] $Arguments
    )

    $stdout = & $Executable @Arguments
    $exit = $LASTEXITCODE
    if ($exit -ne $ExpectedExit) {
        throw "xllock $($Arguments -join ' ') exited $exit, expected $ExpectedExit. stdout: $stdout"
    }
    return ($stdout -join "`n") | ConvertFrom-Json
}

# Stay beneath the repository: a shell started by a packaged desktop app can
# have the user's temporary directory redirected, which the installer refuses.
$workDirectory = Join-Path $repositoryRoot ".tmp/artifact-test/$([Guid]::NewGuid().ToString('N'))"
$binDirectory = Join-Path $workDirectory 'bin'
New-Item -ItemType Directory -Path $workDirectory -Force | Out-Null

try {
    # Positive control: the installer must reject an archive whose checksum
    # does not match, and must not leave an executable behind.
    $tamperedChecksums = Join-Path $workDirectory 'SHA256SUMS.txt'
    [System.IO.File]::WriteAllLines($tamperedChecksums, [string[]] @(('0' * 64) + "  $archiveName"))
    $rejected = $false
    try {
        Invoke-Installer -ChecksumPath $tamperedChecksums -BinDirectory $binDirectory 2>$null
    }
    catch {
        $rejected = $true
    }
    if (-not $rejected -or (Test-Path -LiteralPath (Join-Path $binDirectory $executableName))) {
        throw 'The installer accepted an archive with a mismatched checksum.'
    }

    Invoke-Installer -ChecksumPath $checksums -BinDirectory $binDirectory
    # Reinstalling over an existing executable is the documented upgrade path.
    Invoke-Installer -ChecksumPath $checksums -BinDirectory $binDirectory

    $executable = Join-Path $binDirectory $executableName
    $leftovers = @(Get-ChildItem -LiteralPath $binDirectory -Force | Where-Object Name -NE $executableName)
    if ($leftovers.Count -ne 0) {
        throw "The installer left unexpected entries: $($leftovers.Name -join ', ')"
    }

    $reported = (& $executable --version) -join ' '
    if ($LASTEXITCODE -ne 0 -or $reported -cne "xllock $Version") {
        throw "The installed executable reported '$reported' instead of 'xllock $Version'."
    }

    # One run end to end on placeholder files: status, then a child that
    # saves XLLOCK_OUTPUT, which xllock must publish as the next version.
    $seriesDirectory = Join-Path $workDirectory 'series'
    New-Item -ItemType Directory -Path $seriesDirectory | Out-Null
    $base = Join-Path $seriesDirectory 'Lead_261210_1600.xlsx'
    [System.IO.File]::WriteAllText($base, 'placeholder')

    $status = Invoke-XlLock $executable 0 @('status', '--series', $base)
    if (-not $status.ok -or $status.result.base -cne 'Lead_261210_1600.xlsx' -or $status.metadata.version -cne $Version) {
        throw "Unexpected status document: $($status | ConvertTo-Json -Depth 6 -Compress)"
    }

    $run = Invoke-XlLock $executable 0 @(
        'run', '--series', $base, '--expect-base', 'Lead_261210_1600.xlsx', '--',
        $windowsPowerShell, '-NoProfile', '-Command', 'Set-Content -LiteralPath $env:XLLOCK_OUTPUT -Value next'
    )
    if (-not $run.ok -or -not $run.result.output.published -or
        -not (Test-Path -LiteralPath $run.result.output.path -PathType Leaf)) {
        throw "Unexpected run document: $($run | ConvertTo-Json -Depth 6 -Compress)"
    }

    $moved = Invoke-XlLock $executable 1 @(
        'run', '--series', $base, '--expect-base', 'Lead_261210_1600.xlsx', '--wait', '0', '--',
        $windowsPowerShell, '-NoProfile', '-Command', 'exit 0'
    )
    if ($moved.error.code -cne 'base_moved') {
        throw "Expected base_moved, got: $($moved | ConvertTo-Json -Depth 6 -Compress)"
    }

    Write-Host "Artifact '$archiveName' passed installation and run checks."
}
finally {
    Remove-Item -LiteralPath $workDirectory -Recurse -Force
}
