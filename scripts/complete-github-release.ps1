#Requires -Version 7.2
# Verify a certified xllock release bundle and complete its GitHub Release.
#
# -VerifyOnly checks the bundle and touches nothing on GitHub; the release
# workflow's build job runs it before uploading the bundle. Without it, the
# script creates a draft with generated notes, uploads only missing assets,
# downloads every asset and compares exact bytes, rechecks the tag, publishes,
# and reads the release back and downloads it again before reporting success.
# It never replaces an asset or a tag and never alters a published release.
#
# -Gh replaces `gh` with another executable, or with a .ps1 script run by
# pwsh, so complete-github-release.tests.ps1 can run the whole flow against a
# fake.
[CmdletBinding(DefaultParameterSetName = 'Publish')]
param(
    [Parameter(Mandatory)]
    [string] $Directory,

    # The commit the bundle was built from.
    [Parameter(Mandatory)]
    [string] $Sha,

    [Parameter(Mandatory, ParameterSetName = 'Publish')]
    [string] $Repository,

    [Parameter(Mandatory, ParameterSetName = 'Publish')]
    [string] $Tag,

    [Parameter(Mandatory, ParameterSetName = 'Verify')]
    [switch] $VerifyOnly,

    [Parameter(Mandatory, ParameterSetName = 'Verify')]
    [string] $Version,

    # Holds scripts/install/, which the bundled installers must match.
    [string] $SourceRoot = (Join-Path $PSScriptRoot '..'),

    [string] $Gh = 'gh'
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'

$stableVersionPattern = '^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$'
$releaseFields = 'tagName,isDraft,isPrerelease,name,body,url,assets'

# --- Bundle contract -------------------------------------------------------
# Everything this script assumes about what scripts/publish.ps1 produces in
# target/publish/<version>/ lives in this section.

$checksumFileName = 'SHA256SUMS'
$manifestFileName = 'release-manifest.json'
$targetId = 'win32-x64'
# Files the installer copies out of the archive, sorted ordinally.
$archiveEntries = @('LICENSE.md', 'xllock.exe')
# Shipped as scripts/install/<name> at the source commit with @@VERSION@@
# replaced by the version, as scripts/publish.ps1 renders it.
$installerNames = @('install.ps1')

function Get-ArchiveName([string] $BundleVersion) {
    "xllock-$BundleVersion-$targetId.tar.gz"
}

# release-manifest.json, darty's manifest reduced to one target:
#   { "version": "X.Y.Z", "tag": "vX.Y.Z", "sourceRevision": "<40 hex>",
#     "targets": [ { "target": "win32-x64", "archive": "<archive name>",
#                    "sha256": "<64 hex>", "runtimeCertified": true } ] }
# Fields not named here (such as "compiler") are allowed and not checked.
function Assert-Manifest($Manifest, [string] $BundleVersion, [string] $SourceSha, [string] $ArchiveSha) {
    Assert-True ($Manifest.version -ceq $BundleVersion) "Manifest version '$($Manifest.version)' is not '$BundleVersion'"
    Assert-True ($Manifest.tag -ceq "v$BundleVersion") "Manifest tag '$($Manifest.tag)' is not 'v$BundleVersion'"
    Assert-True ($Manifest.sourceRevision -ceq $SourceSha) "Manifest sourceRevision '$($Manifest.sourceRevision)' is not the source commit $SourceSha"
    $targets = @($Manifest.targets)
    Assert-True ($targets.Count -eq 1 -and $targets[0].target -ceq $targetId) "Release target inventory mismatch: expected exactly '$targetId'"
    $entry = $targets[0]
    Assert-True ($entry.archive -ceq (Get-ArchiveName $BundleVersion)) "Manifest archive '$($entry.archive)' is not '$(Get-ArchiveName $BundleVersion)'"
    Assert-True ($entry.sha256 -ceq $ArchiveSha) 'Release archive checksum mismatch in the manifest'
    Assert-True ($entry.runtimeCertified -is [bool] -and $entry.runtimeCertified) 'Manifest does not record runtime certification for the target'
}

# --- Helpers ---------------------------------------------------------------

function Assert-True([bool] $Condition, [string] $Message) {
    if (-not $Condition) { throw $Message }
}

function Get-Sha256([string] $Path) {
    (Get-FileHash -LiteralPath $Path -Algorithm SHA256).Hash.ToLowerInvariant()
}

function Get-SortedNames([object[]] $Names) {
    $list = [System.Collections.Generic.List[string]]::new()
    foreach ($name in $Names) { $list.Add([string] $name) }
    $list.Sort([System.StringComparer]::Ordinal)
    , $list.ToArray()
}

function Test-SameNames([object[]] $Left, [object[]] $Right) {
    $a = Get-SortedNames $Left
    $b = Get-SortedNames $Right
    if ($a.Count -ne $b.Count) { return $false }
    for ($i = 0; $i -lt $a.Count; $i++) {
        if ($a[$i] -cne $b[$i]) { return $false }
    }
    $true
}

# The inbox bsdtar on Windows: a GNU tar from Git or MSYS earlier on PATH
# reads "C:\..." as a remote host.
function Get-TarPath {
    if ($IsWindows) { Join-Path $env:SystemRoot 'System32\tar.exe' } else { 'tar' }
}

function New-TemporaryDirectory {
    $path = Join-Path ([System.IO.Path]::GetTempPath()) "xllock-release-$([Guid]::NewGuid().ToString('N'))"
    New-Item -ItemType Directory -Path $path | Out-Null
    $path
}

# Runs an executable with exact arguments; returns exit status and both streams.
function Invoke-Process([string[]] $Command) {
    $info = [System.Diagnostics.ProcessStartInfo]::new($Command[0])
    for ($i = 1; $i -lt $Command.Count; $i++) {
        $info.ArgumentList.Add($Command[$i])
    }
    $info.UseShellExecute = $false
    $info.RedirectStandardOutput = $true
    $info.RedirectStandardError = $true
    $info.StandardOutputEncoding = [System.Text.UTF8Encoding]::new($false)
    $info.StandardErrorEncoding = [System.Text.UTF8Encoding]::new($false)
    $process = [System.Diagnostics.Process]::Start($info)
    try {
        $stdout = $process.StandardOutput.ReadToEndAsync()
        $stderr = $process.StandardError.ReadToEndAsync()
        if (-not $process.WaitForExit(300000)) {
            $process.Kill($true)
            throw "$($Command[0]) timed out after 300 seconds"
        }
        $process.WaitForExit()
        [pscustomobject]@{ Status = $process.ExitCode; Stdout = $stdout.Result; Stderr = $stderr.Result }
    }
    finally {
        $process.Dispose()
    }
}

# --- Bundle verification ---------------------------------------------------

# Checks inventory, identity and every checksum; returns the release asset names.
function Assert-ReleaseBundle([string] $BundleDirectory, [string] $BundleVersion, [string] $SourceSha, [string] $InstallerRoot) {
    Assert-True (Test-Path -LiteralPath $BundleDirectory -PathType Container) "Release bundle directory '$BundleDirectory' does not exist"

    $archiveName = Get-ArchiveName $BundleVersion
    $assets = @($archiveName) + $installerNames + @('xllock-explorer.exe')
    $expected = $assets + @($checksumFileName, $manifestFileName)
    $present = @(Get-ChildItem -LiteralPath $BundleDirectory -Force | ForEach-Object Name)
    $missing = @($expected | Where-Object { $present -cnotcontains $_ })
    $extra = @($present | Where-Object { $expected -cnotcontains $_ })
    Assert-True ($missing.Count -eq 0 -and $extra.Count -eq 0) (
        "Release bundle contains missing or unexpected files (missing: $($missing -join ', '); unexpected: $($extra -join ', '))")
    foreach ($name in $expected) {
        Assert-True (Test-Path -LiteralPath (Join-Path $BundleDirectory $name) -PathType Leaf) "Release bundle entry '$name' is not a file"
    }

    # The checksum file covers every other asset, in darty's format: one
    # "<sha256>  <name>" line per asset, LF-terminated, archive first.
    $checksumText = -join ($assets | ForEach-Object { "$(Get-Sha256 (Join-Path $BundleDirectory $_))  $_`n" })
    $actualChecksums = [System.IO.File]::ReadAllText((Join-Path $BundleDirectory $checksumFileName), [System.Text.UTF8Encoding]::new($false, $true))
    Assert-True ($actualChecksums -ceq $checksumText) "$checksumFileName does not match the bundle's assets"

    $archiveSha = Get-Sha256 (Join-Path $BundleDirectory $archiveName)
    $manifest = Get-Content -LiteralPath (Join-Path $BundleDirectory $manifestFileName) -Raw | ConvertFrom-Json
    Assert-Manifest $manifest $BundleVersion $SourceSha $archiveSha

    foreach ($name in $installerNames) {
        $source = Join-Path $InstallerRoot "scripts/install/$name"
        Assert-True (Test-Path -LiteralPath $source -PathType Leaf) "Source installer '$source' does not exist"
        $rendered = [System.IO.File]::ReadAllText($source).Replace('@@VERSION@@', $BundleVersion)
        $renderedBytes = [System.Text.UTF8Encoding]::new($false).GetBytes($rendered)
        $bundledBytes = [System.IO.File]::ReadAllBytes((Join-Path $BundleDirectory $name))
        Assert-True ([System.Linq.Enumerable]::SequenceEqual([byte[]] $renderedBytes, [byte[]] $bundledBytes)) "Installer $name differs from source"
    }

    $listing = Invoke-Process @((Get-TarPath), '-tzf', (Join-Path $BundleDirectory $archiveName))
    Assert-True ($listing.Status -eq 0) "Could not list $archiveName`: $($listing.Stderr)"
    $entries = @($listing.Stdout -split "`r?`n" | Where-Object { $_ -ne '' })
    Assert-True (Test-SameNames $entries $archiveEntries) "Archive holds '$($entries -join ', ')', expected exactly '$($archiveEntries -join ', ')'"

    # Every file is a release asset, the checksum file and manifest included.
    , $expected
}

# --- GitHub Release completion ---------------------------------------------

function Complete-GitHubRelease {
    $assets = Assert-ReleaseBundle $Directory $bundleVersion $Sha $SourceRoot

    # Typed: an if expression unrolls a one-element array to a string, and
    # string + arguments would concatenate into one bogus command name.
    [string[]] $ghCommand = if ($Gh -like '*.ps1') { 'pwsh', '-NoProfile', '-File', $Gh } else { , $Gh }
    $gh = {
        param([string[]] $Arguments)
        Invoke-Process ($ghCommand + $Arguments)
    }
    $checked = {
        param([string[]] $Arguments)
        $result = & $gh $Arguments
        if ($result.Status -ne 0) {
            throw "gh $($Arguments[0..1] -join ' ') failed: $(if ($result.Stderr) { $result.Stderr } else { $result.Stdout })"
        }
        $result.Stdout.Trim()
    }
    # Resolves the tag itself, annotated tags included, not release metadata.
    $verifyTag = {
        $resolved = & $checked @('api', "repos/$Repository/commits/$Tag", '--jq', '.sha')
        Assert-True ($resolved -ceq $Sha) 'Remote tag no longer identifies the certified source'
    }
    $verifyRelease = {
        param($Release, [bool] $AllowDraft)
        Assert-True ($Release.tagName -ceq $Tag) 'GitHub Release tag does not match validated source'
        Assert-True ($Release.isPrerelease -is [bool] -and -not $Release.isPrerelease) 'GitHub Release must not be a prerelease'
        Assert-True ($Release.isDraft -is [bool]) 'Invalid draft state'
        if (-not $AllowDraft) { Assert-True (-not $Release.isDraft) 'GitHub Release must be published' }
        foreach ($field in 'name', 'body', 'url') {
            $value = $Release.$field
            Assert-True ($value -is [string] -and $value.Trim()) "GitHub Release has no $field"
        }
        Assert-True ($null -ne $Release.assets) 'Release assets are missing'
        $Release
    }
    # Returns $null only when GitHub says plainly that no release exists.
    $readRelease = {
        $result = & $gh @('release', 'view', $Tag, '--repo', $Repository, '--json', $releaseFields)
        if ($result.Status -ne 0 -and $result.Stderr -match '^release not found(?: \(HTTP 404\))?\s*$') { return $null }
        Assert-True ($result.Status -eq 0) "Could not inspect GitHub Release: $(if ($result.Stderr) { $result.Stderr } else { $result.Stdout })"
        & $verifyRelease ($result.Stdout | ConvertFrom-Json) $true
    }
    $verifyDownloads = {
        param($Release, [bool] $Complete)
        $names = @($Release.assets | ForEach-Object { [string] $_.name })
        $unique = @($names | Sort-Object -Unique -CaseSensitive)
        Assert-True ($unique.Count -eq $names.Count) 'Duplicate release assets'
        Assert-True (@($names | Where-Object { $assets -cnotcontains $_ }).Count -eq 0) 'Unexpected release assets'
        if ($Complete) { Assert-True (Test-SameNames $names $assets) 'Release is missing required assets' }
        if ($names.Count -eq 0) { return }
        $downloaded = New-TemporaryDirectory
        try {
            & $checked @('release', 'download', $Tag, '--repo', $Repository, '--dir', $downloaded) | Out-Null
            $got = @(Get-ChildItem -LiteralPath $downloaded -Force | ForEach-Object Name)
            Assert-True (Test-SameNames $got $names) 'Downloaded release inventory changed'
            foreach ($name in $names) {
                Assert-True ((Get-Sha256 (Join-Path $downloaded $name)) -ceq (Get-Sha256 (Join-Path $Directory $name))) (
                    "Remote $name differs from the certified bundle; existing assets were not changed")
            }
        }
        finally {
            Remove-Item -LiteralPath $downloaded -Recurse -Force
        }
    }

    & $verifyTag
    $release = & $readRelease
    $existed = $null -ne $release
    if (-not $existed) {
        $created = & $gh @('release', 'create', $Tag, '--repo', $Repository, '--target', $Sha,
            '--verify-tag', '--draft', '--title', $Tag, '--generate-notes')
        $release = & $readRelease
        Assert-True ($null -ne $release) "Draft could not be verified after creation: $($created.Stderr)$($created.Stdout)"
    }
    & $verifyDownloads $release (-not $release.isDraft)
    if ($release.isDraft) {
        $existing = @($release.assets | ForEach-Object { [string] $_.name })
        $missing = @($assets | Where-Object { $existing -cnotcontains $_ })
        if ($missing.Count -gt 0) {
            $paths = @($missing | ForEach-Object { (Resolve-Path -LiteralPath (Join-Path $Directory $_)).ProviderPath })
            & $checked (@('release', 'upload', $Tag, '--repo', $Repository) + $paths) | Out-Null
        }
        $release = & $readRelease
        Assert-True ($null -ne $release) 'Draft disappeared during upload'
        & $verifyDownloads $release $true
        & $verifyTag
        if ($release.isDraft) {
            & $checked @('release', 'edit', $Tag, '--repo', $Repository, '--draft=false') | Out-Null
        }
    }
    $release = & $readRelease
    Assert-True ($null -ne $release) 'Release disappeared after publication'
    & $verifyRelease $release $false | Out-Null
    & $verifyDownloads $release $true
    "$(if ($existed) { 'verified-or-resumed' } else { 'published' }): $($release.url)"
}

# --- Entry point -----------------------------------------------------------

try {
    Assert-True ($Sha -cmatch '^[0-9a-f]{40}$') "Source commit '$Sha' is not a full lowercase SHA"
    $Directory = [System.IO.Path]::GetFullPath($Directory)
    $SourceRoot = [System.IO.Path]::GetFullPath($SourceRoot)
    if ($VerifyOnly) {
        Assert-True ($Version -cmatch $stableVersionPattern) "Version '$Version' is not a stable X.Y.Z version"
        Assert-ReleaseBundle $Directory $Version $Sha $SourceRoot | Out-Null
        Write-Output "verified: $Directory holds the certified bundle for $Version at $Sha"
    }
    else {
        Assert-True ($Repository -cmatch '^[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+$') "Repository '$Repository' is not OWNER/REPO"
        Assert-True ($Tag -cmatch '^v(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$') "Tag '$Tag' is not a stable vX.Y.Z tag"
        $bundleVersion = $Tag.Substring(1)
        Complete-GitHubRelease
    }
}
catch {
    $suffix = if ($VerifyOnly) { '' } else {
        "`nRelease completion stopped. Existing tags and assets were not replaced; inspect the draft or published release before retrying."
    }
    [Console]::Error.WriteLine("$($_.Exception.Message)$suffix")
    exit 1
}
