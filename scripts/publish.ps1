# Build the release assets for one version into target/publish/<version>/,
# certify them with test-artifact.ps1, and record the result in
# release-manifest.json. Windows x64 only.
#
# The bundle is exactly, and the release workflow and `xllock upgrade` rely
# on it:
#   xllock-<version>-win32-x64.tar.gz  xllock.exe and LICENSE.md, regular files
#   install.ps1                        scripts/install/install.ps1, version filled in
#   xllock-explorer.exe                optional per-user Explorer launcher
#   SHA256SUMS                         "<sha256>  <name>" LF lines for the three above
#   release-manifest.json              version, tag, sourceRevision, compiler,
#                                      targets[{target, archive, sha256, runtimeCertified}]
[CmdletBinding()]
param(
    [Parameter(Mandatory, Position = 0)]
    [string] $Version
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'

$semanticVersionPattern = '^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)(?:-((?:0|[1-9][0-9]*|[0-9]*[A-Za-z-][0-9A-Za-z-]*)(?:\.(?:0|[1-9][0-9]*|[0-9]*[A-Za-z-][0-9A-Za-z-]*))*))?$'

if ($Version.Length -gt 128 -or $Version -cnotmatch $semanticVersionPattern) {
    throw "Version '$Version' is not a valid semantic version (for example, 1.2.3 or 1.2.3-rc.1). Build metadata is not accepted because the executable reports its version without it."
}

$repositoryRoot = [System.IO.Path]::GetFullPath((Join-Path $PSScriptRoot '..'))
$publishRoot = Join-Path $repositoryRoot 'target/publish'
$versionDirectory = Join-Path $publishRoot $Version
$target = 'win32-x64'
$archiveName = "xllock-$Version-$target.tar.gz"
$installerName = 'install.ps1'
$launcherName = 'xllock-explorer.exe'
$utf8 = [System.Text.UTF8Encoding]::new($false)

if (Test-Path -LiteralPath $versionDirectory) {
    throw "Release '$Version' already exists at '$versionDirectory'. Versioned releases are immutable."
}

function Invoke-NativeCommand {
    param(
        [Parameter(Mandatory)] [string] $FilePath,
        [string[]] $ArgumentList = @()
    )

    Write-Host "> $FilePath $($ArgumentList -join ' ')"
    & $FilePath @ArgumentList
    if ($LASTEXITCODE -ne 0) {
        throw "Command '$FilePath' failed with exit code $LASTEXITCODE."
    }
}

function Get-Sha256([string] $Path) {
    (Get-FileHash -LiteralPath $Path -Algorithm SHA256).Hash.ToLowerInvariant()
}

Push-Location $repositoryRoot
try {
    # The executable reports the workspace version, not the tag, so a tag
    # that disagrees with Cargo.toml must fail before anything is built.
    $metadata = (& cargo metadata --no-deps --format-version 1 --locked) -join "`n" | ConvertFrom-Json
    if ($LASTEXITCODE -ne 0) {
        throw "cargo metadata failed with exit code $LASTEXITCODE."
    }
    $cliVersions = @($metadata.packages | Where-Object { $_.name -ceq 'xllock-cli' } | ForEach-Object { $_.version })
    if ($cliVersions.Count -ne 1 -or $cliVersions[0] -cne $Version) {
        throw "Cargo.toml has xllock-cli version '$($cliVersions -join ', ')', not '$Version'. Bump the workspace version before releasing."
    }

    $sourceRevision = (& git rev-parse HEAD) -join ''
    if ($LASTEXITCODE -ne 0 -or $sourceRevision -cnotmatch '^[0-9a-f]{40}$') {
        throw 'Could not read the source commit with git rev-parse HEAD.'
    }
    if (@(& git status --porcelain --untracked-files=no).Count -ne 0) {
        Write-Warning "The working tree differs from $sourceRevision; release-manifest.json names that commit anyway."
    }
    $rustc = (& rustc --version) -join ''
    if ($LASTEXITCODE -ne 0 -or $rustc -cnotmatch '^rustc (?<version>\S+)') {
        throw 'Could not read the compiler version with rustc --version.'
    }
    $compiler = "rustc@$($Matches['version'])"

    # Only the xllock binary: xllock-test-child is the process tests' child
    # and is never shipped.
    Invoke-NativeCommand -FilePath 'cargo' -ArgumentList @(
        'build', '--release', '--locked', '--package', 'xllock-cli', '--bin', 'xllock'
    )
    $executable = Join-Path $repositoryRoot 'target/release/xllock.exe'

    # The XLLOCK_FIXTURE_* test hooks exist only in debug builds; a release
    # executable that names one could be pointed at another release origin.
    $text = [System.Text.Encoding]::Latin1.GetString([System.IO.File]::ReadAllBytes($executable))
    if ($text.Contains('XLLOCK_FIXTURE_')) {
        throw 'Refusing an executable that contains the XLLOCK_FIXTURE_ test hooks.'
    }

    New-Item -ItemType Directory -Path $publishRoot -Force | Out-Null
    $bundleDirectory = Join-Path $publishRoot ".staging-$([Guid]::NewGuid().ToString('N'))"
    New-Item -ItemType Directory -Path $bundleDirectory | Out-Null
    try {
        # The installer and `xllock upgrade` require these two regular files
        # and accept others only as plain top-level regular files that are
        # not executables; this release ships exactly these two. The inbox
        # bsdtar: a GNU tar from Git earlier on PATH misreads drive-letter
        # paths. USTAR keeps pax extension headers out of the archive.
        $tar = Join-Path $env:SystemRoot 'System32\tar.exe'
        $archive = Join-Path $bundleDirectory $archiveName
        Invoke-NativeCommand -FilePath $tar -ArgumentList @(
            '--format', 'ustar', '-czf', $archive,
            '-C', (Split-Path -Parent $executable), 'xllock.exe',
            '-C', $repositoryRoot, 'LICENSE.md'
        )

        # The installer accepts only this release's archive.
        $template = [System.IO.File]::ReadAllText((Join-Path $repositoryRoot "scripts/install/$installerName"))
        $installer = $template.Replace('@@VERSION@@', $Version)
        if ($installer.Contains('@@')) {
            throw "scripts/install/$installerName has a placeholder other than @@VERSION@@."
        }
        [System.IO.File]::WriteAllText((Join-Path $bundleDirectory $installerName), $installer, $utf8)

        # Existing clients reject any archive containing a second executable.
        & (Join-Path $PSScriptRoot 'build-explorer.ps1') -OutputPath (Join-Path $bundleDirectory $launcherName) -Cli $executable

        $checksumText = -join (@($archiveName, $installerName, $launcherName) |
                ForEach-Object { "$(Get-Sha256 (Join-Path $bundleDirectory $_))  $_`n" })
        [System.IO.File]::WriteAllText((Join-Path $bundleDirectory 'SHA256SUMS'), $checksumText, $utf8)

        # Throws unless the installed executable passed every check.
        & (Join-Path $PSScriptRoot 'test-artifact.ps1') -ReleaseDirectory $bundleDirectory -Version $Version

        # Written only after certification, so runtimeCertified is true
        # exactly when test-artifact.ps1 ran the installed executable.
        $manifest = [ordered]@{
            version        = $Version
            tag            = "v$Version"
            sourceRevision = $sourceRevision
            compiler       = $compiler
            targets        = @(
                [ordered]@{
                    target           = $target
                    archive          = $archiveName
                    sha256           = Get-Sha256 $archive
                    runtimeCertified = $true
                }
            )
        }
        [System.IO.File]::WriteAllText((Join-Path $bundleDirectory 'release-manifest.json'),
            ($manifest | ConvertTo-Json -Depth 5) + "`n", $utf8)

        $expected = @($archiveName, $installerName, $launcherName, 'SHA256SUMS', 'release-manifest.json') | Sort-Object
        $present = @(Get-ChildItem -LiteralPath $bundleDirectory -Force | ForEach-Object Name) | Sort-Object
        if (($present -join '|') -cne ($expected -join '|')) {
            throw "The bundle holds '$($present -join ', ')', not exactly '$($expected -join ', ')'."
        }

        [System.IO.Directory]::Move($bundleDirectory, $versionDirectory)
    }
    finally {
        if (Test-Path -LiteralPath $bundleDirectory) {
            Remove-Item -LiteralPath $bundleDirectory -Recurse -Force
        }
    }

    Write-Host "Release artifacts created at '$versionDirectory':"
    Get-ChildItem -LiteralPath $versionDirectory -File |
        Sort-Object -Property Name |
        ForEach-Object { Write-Host "  $($_.Name)" }
}
finally {
    Pop-Location
}
