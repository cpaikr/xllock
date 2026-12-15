# Certify a release directory produced by publish.ps1: install the archive
# through the release installer, check the receipt it writes and the archive
# rule on repacked copies of the archive, then run the
# installed executable against a series of placeholder files (run, audit,
# hook) and its upgrade refusals. Needs no Excel and no network: every upgrade it runs is refused
# before any request.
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
$target = 'win32-x64'
$archiveName = "xllock-$Version-$target.tar.gz"
$archive = Join-Path $ReleaseDirectory $archiveName
$checksums = Join-Path $ReleaseDirectory 'SHA256SUMS'
$executableName = 'xllock.exe'
$receiptName = '.xllock-receipt.json'
# Run under the inbox Windows PowerShell 5.1: it is the host a user without
# PowerShell 7 has, and the stricter of the two.
$windowsPowerShell = Join-Path $env:SystemRoot 'System32\WindowsPowerShell\v1.0\powershell.exe'

$tar = Join-Path $env:SystemRoot 'System32\tar.exe'

function Invoke-Installer {
    param(
        [Parameter(Mandatory)] [string] $ChecksumPath,
        [Parameter(Mandatory)] [string] $BinDirectory,
        [string] $ArchivePath = $archive,
        [switch] $Explorer
    )

    $extra = @()
    if ($Explorer) { $extra += '-Explorer' }
    & $windowsPowerShell -NoProfile -ExecutionPolicy Bypass -File (Join-Path $ReleaseDirectory 'install.ps1') `
        -Archive $ArchivePath -Checksums $ChecksumPath -BinDirectory $BinDirectory @extra | Write-Host
    if ($LASTEXITCODE -ne 0) {
        throw "install.ps1 failed with exit code $LASTEXITCODE."
    }
}

# Runs the installer with a checksum list that does not match the archive and
# requires it to fail.
function Assert-TamperedInstallRejected([string] $BinDirectory) {
    $tamperedChecksums = Join-Path $workDirectory 'tampered-SHA256SUMS'
    [System.IO.File]::WriteAllText($tamperedChecksums, ('0' * 64) + "  $archiveName`n")
    $rejected = $false
    try {
        Invoke-Installer -ChecksumPath $tamperedChecksums -BinDirectory $BinDirectory 2>$null
    }
    catch {
        $rejected = $true
    }
    if (-not $rejected) {
        throw 'The installer accepted an archive with a mismatched checksum.'
    }
}

# Runs xllock and returns its parsed stdout document.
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

function Get-Sha256([string] $Path) {
    (Get-FileHash -LiteralPath $Path -Algorithm SHA256).Hash.ToLowerInvariant()
}

# Repacks the release archive with $Extra files added and installs it into a
# fresh folder; returns whether the installer accepted it. A refused archive
# must leave no executable behind.
function Test-VariantInstall([string] $Name, [string[]] $Extra) {
    $variant = Join-Path $workDirectory "variant-$Name"
    $contents = Join-Path $variant 'contents'
    New-Item -ItemType Directory -Path $contents -Force | Out-Null
    & $tar -xzf $archive -C $contents
    if ($LASTEXITCODE -ne 0) { throw 'Could not unpack the release archive.' }
    foreach ($entry in $Extra) {
        $path = Join-Path $contents $entry
        New-Item -ItemType Directory -Path (Split-Path -Parent $path) -Force | Out-Null
        [System.IO.File]::WriteAllText($path, 'extra')
    }
    $variantArchive = Join-Path $variant $archiveName
    & $tar -czf $variantArchive -C $contents $executableName 'LICENSE.md' @Extra
    if ($LASTEXITCODE -ne 0) { throw 'Could not repack the release archive.' }
    $variantChecksums = Join-Path $variant 'SHA256SUMS'
    [System.IO.File]::WriteAllText($variantChecksums, "$(Get-Sha256 $variantArchive)  $archiveName`n")
    $variantBin = Join-Path $variant 'bin'
    try {
        Invoke-Installer -ChecksumPath $variantChecksums -BinDirectory $variantBin -ArchivePath $variantArchive 2>$null
    }
    catch {
        if (Test-Path -LiteralPath (Join-Path $variantBin $executableName)) {
            throw "A refused '$Name' archive left an executable behind."
        }
        return $false
    }
    $installed = @(Get-ChildItem -LiteralPath $variantBin -Force | ForEach-Object Name | Sort-Object)
    if (($installed -join '|') -cne "$receiptName|$executableName") {
        throw "The '$Name' archive installed unexpected entries: $($installed -join ', ')"
    }
    return $true
}

# Stay beneath the repository: a shell started by a packaged desktop app can
# have the user's temporary directory redirected, which the installer refuses.
$workDirectory = Join-Path $repositoryRoot ".tmp/artifact-test/$([Guid]::NewGuid().ToString('N'))"
$binDirectory = Join-Path $workDirectory 'bin'
New-Item -ItemType Directory -Path $workDirectory -Force | Out-Null

try {
    # Positive control: a mismatched checksum must leave no executable behind.
    Assert-TamperedInstallRejected $binDirectory
    if (Test-Path -LiteralPath (Join-Path $binDirectory $executableName)) {
        throw 'A rejected installation left an executable behind.'
    }

    Invoke-Installer -ChecksumPath $checksums -BinDirectory $binDirectory
    # Reinstalling over an existing installation repairs or replaces it.
    Invoke-Installer -ChecksumPath $checksums -BinDirectory $binDirectory

    $executable = Join-Path $binDirectory $executableName
    $receiptPath = Join-Path $binDirectory $receiptName
    $entries = @(Get-ChildItem -LiteralPath $binDirectory -Force | ForEach-Object Name | Sort-Object)
    if (($entries -join '|') -cne "$receiptName|$executableName") {
        throw "The installer left unexpected entries: $($entries -join ', ')"
    }

    $reported = (& $executable --version) -join ' '
    if ($LASTEXITCODE -ne 0 -or $reported -cne "xllock $Version") {
        throw "The installed executable reported '$reported' instead of 'xllock $Version'."
    }

    # The optional launcher ships separately. Check the exact asset and the
    # installed CLI's compatibility without touching Explorer or Excel.
    $launcher = Join-Path $ReleaseDirectory 'xllock-explorer.exe'
    $expected = "$(Get-Sha256 $launcher)  xllock-explorer.exe"
    $listed = @(Get-Content -LiteralPath $checksums | Where-Object { $_ -match '  xllock-explorer\.exe$' })
    if ($listed.Count -ne 1 -or $listed[0] -cne $expected -or
        [Reflection.AssemblyName]::GetAssemblyName($launcher).Name -cne 'xllock-explorer') {
        throw 'Explorer launcher identity or checksum mismatch.'
    }
    $installedLauncher = Join-Path $binDirectory 'xllock-explorer.exe'
    & (Join-Path $repositoryRoot 'explorer/tests/test-bootstrap.ps1') -Launcher $launcher -Cli $executable
    $badList = Join-Path $workDirectory 'bad-launcher-SHA256SUMS'
    [IO.File]::WriteAllText($badList, (Get-Content -LiteralPath $checksums -Raw).Replace($expected, ('0' * 64) + '  xllock-explorer.exe'))
    $rejected = $false
    try { Invoke-Installer -ChecksumPath $badList -BinDirectory $binDirectory -Explorer 2>$null }
    catch { $rejected = $true }
    if (-not $rejected -or (Test-Path -LiteralPath $installedLauncher)) {
        throw 'Invalid Explorer checksum was accepted.'
    }
    Invoke-Installer -ChecksumPath $checksums -BinDirectory $binDirectory -Explorer
    Invoke-Installer -ChecksumPath $checksums -BinDirectory $binDirectory -Explorer
    if ((Get-Sha256 $launcher) -cne (Get-Sha256 $installedLauncher)) { throw 'Installed launcher mismatch.' }
    $check = [Diagnostics.ProcessStartInfo]::new($installedLauncher, '--check')
    $check.UseShellExecute = $false
    $process = [Diagnostics.Process]::Start($check)
    try {
        if (-not $process.WaitForExit(15000)) {
            $process.Kill()
            throw 'The Explorer compatibility check timed out.'
        }
        if ($process.ExitCode -ne 0) { throw 'The launcher rejected the installed CLI.' }
    }
    finally {
        $process.Dispose()
    }

    # The receipt `xllock upgrade` manages the installation by.
    $receiptBytes = [System.IO.File]::ReadAllBytes($receiptPath)
    $receipt = [System.Text.Encoding]::UTF8.GetString($receiptBytes) | ConvertFrom-Json
    $expectedReceipt = [ordered]@{
        schemaVersion     = 1
        manager           = 'standalone'
        version           = $Version
        target            = $target
        executable        = $executable
        releaseRepository = 'cpaikr/xllock'
        releaseTag        = "v$Version"
        assetName         = $archiveName
        sha256            = Get-Sha256 $executable
    }
    $actualNames = @($receipt.PSObject.Properties | ForEach-Object Name)
    if (($actualNames -join '|') -cne (@($expectedReceipt.Keys) -join '|')) {
        throw "The receipt has fields '$($actualNames -join ', ')'."
    }
    foreach ($key in $expectedReceipt.Keys) {
        if ($receipt.$key -cne $expectedReceipt[$key]) {
            throw "The receipt's $key is '$($receipt.$key)', not '$($expectedReceipt[$key])'."
        }
    }

    # A failed reinstall leaves the executable and its receipt as they were.
    $executableHash = Get-Sha256 $executable
    Assert-TamperedInstallRejected $binDirectory
    if ((Get-Sha256 $executable) -cne $executableHash -or
        [Convert]::ToBase64String([System.IO.File]::ReadAllBytes($receiptPath)) -cne [Convert]::ToBase64String($receiptBytes)) {
        throw 'A rejected installation changed the existing executable or receipt.'
    }

    # The archive rule installed clients keep: an extra plain file is ignored
    # and never extracted; a nested path or a second executable is refused.
    if (-not (Test-VariantInstall 'notices' @('THIRD-PARTY-NOTICES.txt'))) {
        throw 'The installer refused an archive with an extra plain file.'
    }
    foreach ($case in @(@{ Name = 'nested'; Extra = 'notices/THIRD-PARTY-NOTICES.txt' },
            @{ Name = 'second-exe'; Extra = 'helper.exe' })) {
        if (Test-VariantInstall $case.Name @($case.Extra)) {
            throw "The installer accepted an archive with a $($case.Name) entry."
        }
    }

    # One run end to end on placeholder files: status, then a child that
    # saves XLLOCK_OUTPUT, which xllock must publish as the next version.
    $seriesDirectory = Join-Path $workDirectory 'series'
    New-Item -ItemType Directory -Path $seriesDirectory | Out-Null
    $base = Join-Path $seriesDirectory 'Lead_261210_1600.xlsx'
    [System.IO.File]::WriteAllText($base, 'placeholder')

    $status = Invoke-XlLock $executable 0 @('status', '--series', $base)
    $activity = Invoke-XlLock $executable 0 @('activity', '--series', $base)
    $idle = Invoke-XlLock $executable 0 @('wait', '--series', $base, '--timeout', '0', '--message', 'Check availability')
    if ($activity.result.lock.held -or $activity.result.waiters.Count -or
        $activity.result.base -cne $status.result.base -or $idle.result.base -cne $status.result.base) {
        throw 'Expected idle activity and immediate admission for the installed CLI.'
    }
    if (-not $status.ok -or $status.result.base -cne 'Lead_261210_1600.xlsx' -or $status.metadata.version -cne $Version) {
        throw "Unexpected status document: $($status | ConvertTo-Json -Depth 6 -Compress)"
    }

    $run = Invoke-XlLock $executable 0 @(
        'run', '--series', $base, '--expect-base', 'Lead_261210_1600.xlsx',
        '--expect-base-sha256', $status.result.baseSha256, '--message', 'Update forecast', '--',
        $windowsPowerShell, '-NoProfile', '-Command', 'Set-Content -LiteralPath $env:XLLOCK_OUTPUT -Value next'
    )
    if (-not $run.ok -or -not $run.result.output.published -or $run.result.message -cne 'Update forecast' -or
        -not (Test-Path -LiteralPath $run.result.output.path -PathType Leaf)) {
        throw "Unexpected run document: $($run | ConvertTo-Json -Depth 6 -Compress)"
    }

    $moved = Invoke-XlLock $executable 1 @(
        'run', '--series', $base, '--expect-base', 'Lead_261210_1600.xlsx', '--wait', '0', '--message', 'Edit inputs', '--',
        $windowsPowerShell, '-NoProfile', '-Command', 'exit 0'
    )
    if ($moved.error.code -cne 'base_moved' -or $moved.error.details.publications[0].message -cne 'Update forecast') {
        throw "Expected base_moved, got: $($moved | ConvertTo-Json -Depth 6 -Compress)"
    }

    # A version saved outside xllock: audit lists it, and the hook reports
    # it once after a first call that only remembers. The hook's cache goes
    # to a TMP folder inside the work folder.
    $hookTemp = Join-Path $workDirectory 'hook-temp'
    New-Item -ItemType Directory -Path $hookTemp | Out-Null
    function Invoke-Hook {
        $savedTemp = $env:TMP, $env:TEMP
        $env:TMP = $hookTemp; $env:TEMP = $hookTemp
        try {
            $errFile = Join-Path $workDirectory 'hook.err'
            $process = Start-Process -FilePath $executable -ArgumentList 'hook' -WorkingDirectory $seriesDirectory `
                -NoNewWindow -Wait -PassThru -RedirectStandardError $errFile `
                -RedirectStandardOutput (Join-Path $workDirectory 'hook.out')
            return @{ Exit = $process.ExitCode; Stderr = [System.IO.File]::ReadAllText($errFile) }
        }
        finally {
            $env:TMP, $env:TEMP = $savedTemp
        }
    }
    $first = Invoke-Hook
    if ($first.Exit -ne 0 -or $first.Stderr) { throw "The first hook was not silent: $($first.Exit) $($first.Stderr)" }
    [System.IO.File]::WriteAllText((Join-Path $seriesDirectory 'Lead_991231_0000.xlsx'), 'saved outside')
    $audit = Invoke-XlLock $executable 0 @('audit', '--root', $seriesDirectory)
    if (@($audit.result.series).Count -ne 1 -or
        (@($audit.result.series[0].unrecorded) -join '|') -cne 'Lead_991231_0000.xlsx') {
        throw "Unexpected audit document: $($audit | ConvertTo-Json -Depth 6 -Compress)"
    }
    $report = Invoke-Hook
    if ($report.Exit -ne 2 -or -not $report.Stderr.Contains('Lead_991231_0000.xlsx was saved outside xllock')) {
        throw "The hook did not report the version: $($report.Exit) $($report.Stderr)"
    }
    $again = Invoke-Hook
    if ($again.Exit -ne 0 -or $again.Stderr) { throw "The hook reported a version twice: $($again.Stderr)" }

    # `xllock upgrade` refuses an executable without a matching receipt
    # before it makes any request. A copy of the installed executable stands
    # in, so the installation itself is never at risk. A pre-release refuses
    # every upgrade first, since only stable releases upgrade.
    $stable = $Version -cnotmatch '-'
    $unmanagedDirectory = Join-Path $workDirectory 'unmanaged'
    New-Item -ItemType Directory -Path $unmanagedDirectory | Out-Null
    $copy = Join-Path $unmanagedDirectory $executableName
    Copy-Item -LiteralPath $executable -Destination $copy
    $unmanaged = Invoke-XlLock $copy 1 @('upgrade', '--check')
    if ($unmanaged.error.code -cne $(if ($stable) { 'unmanaged_installation' } else { 'upgrade_unsupported' })) {
        throw "Expected unmanaged_installation, got: $($unmanaged | ConvertTo-Json -Depth 6 -Compress)"
    }
    $expectedReceipt.executable = $copy
    $expectedReceipt.version = '0.0.1'
    [System.IO.File]::WriteAllText((Join-Path $unmanagedDirectory $receiptName),
        ($expectedReceipt | ConvertTo-Json -Compress) + "`n")
    $mismatch = Invoke-XlLock $copy 1 @('upgrade')
    if ($mismatch.error.code -cne $(if ($stable) { 'upgrade_receipt_mismatch' } else { 'upgrade_unsupported' })) {
        throw "Expected upgrade_receipt_mismatch, got: $($mismatch | ConvertTo-Json -Depth 6 -Compress)"
    }
    $leftovers = @(Get-ChildItem -LiteralPath $unmanagedDirectory -Force | ForEach-Object Name | Sort-Object)
    if (($leftovers -join '|') -cne "$receiptName|$executableName") {
        throw "A refused upgrade changed its directory: $($leftovers -join ', ')"
    }

    Write-Host "Artifact '$archiveName' passed installation, receipt, run, audit, hook, and upgrade-refusal checks."
}
finally {
    Remove-Item -LiteralPath $workDirectory -Recurse -Force
}
