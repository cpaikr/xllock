#Requires -Version 7.2
# Exercise complete-github-release.ps1 on hand-made bundles and a fake `gh`.
# Writes only under -WorkDirectory; never calls GitHub.
[CmdletBinding()]
param(
    [string] $WorkDirectory = (Join-Path $PSScriptRoot '../.tmp/complete-github-release-tests')
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'

$publisher = Join-Path $PSScriptRoot 'complete-github-release.ps1'
$version = '0.1.0'
$tag = "v$version"
$sourceSha = 'a' * 40
$repository = 'example/xllock'
$WorkDirectory = [System.IO.Path]::GetFullPath($WorkDirectory)
$tar = if ($IsWindows) { Join-Path $env:SystemRoot 'System32\tar.exe' } else { 'tar' }
if (Test-Path -LiteralPath $WorkDirectory) { Remove-Item -LiteralPath $WorkDirectory -Recurse -Force }
New-Item -ItemType Directory -Path $WorkDirectory | Out-Null

# A source root with its own installer, so the tests do not depend on the
# real scripts/install/install.ps1.
$sourceRoot = Join-Path $WorkDirectory 'source'
New-Item -ItemType Directory -Path (Join-Path $sourceRoot 'scripts/install') | Out-Null
Set-Content -LiteralPath (Join-Path $sourceRoot 'scripts/install/install.ps1') -Value "# placeholder installer for '@@VERSION@@'" -NoNewline

function Get-Sha256([string] $Path) {
    (Get-FileHash -LiteralPath $Path -Algorithm SHA256).Hash.ToLowerInvariant()
}

function Write-Checksums([string] $Bundle, [string[]] $Names) {
    $text = -join ($Names | ForEach-Object { "$(Get-Sha256 (Join-Path $Bundle $_))  $_`n" })
    [System.IO.File]::WriteAllText((Join-Path $Bundle 'SHA256SUMS'), $text, [System.Text.UTF8Encoding]::new($false))
}

function Write-Manifest([string] $Bundle, [hashtable] $Manifest) {
    $Manifest | ConvertTo-Json -Depth 5 | Set-Content -LiteralPath (Join-Path $Bundle 'release-manifest.json')
}

# A correct bundle for $BundleVersion, as publish.ps1 is expected to make it.
function New-Bundle([string] $Name, [string] $BundleVersion = $version) {
    $bundle = Join-Path $WorkDirectory $Name
    $stage = Join-Path $WorkDirectory "$Name-stage"
    New-Item -ItemType Directory -Path $bundle, $stage | Out-Null
    Set-Content -LiteralPath (Join-Path $stage 'xllock.exe') -Value 'placeholder executable' -NoNewline
    Set-Content -LiteralPath (Join-Path $stage 'LICENSE.md') -Value 'placeholder license' -NoNewline
    $archive = "xllock-$BundleVersion-win32-x64.tar.gz"
    & $tar -czf (Join-Path $bundle $archive) -C $stage 'xllock.exe' 'LICENSE.md'
    if ($LASTEXITCODE -ne 0) { throw 'tar failed' }
    # Rendered as publish.ps1 does it.
    $template = [System.IO.File]::ReadAllText((Join-Path $sourceRoot 'scripts/install/install.ps1'))
    [System.IO.File]::WriteAllText((Join-Path $bundle 'install.ps1'), $template.Replace('@@VERSION@@', $BundleVersion), [System.Text.UTF8Encoding]::new($false))
    Set-Content -LiteralPath (Join-Path $bundle 'xllock-explorer.exe') -Value 'placeholder launcher' -NoNewline
    Write-Checksums $bundle @($archive, 'install.ps1', 'xllock-explorer.exe')
    Write-Manifest $bundle @{
        version = $BundleVersion; tag = "v$BundleVersion"; sourceRevision = $sourceSha; compiler = 'rustc@1.92.0'
        targets = @(@{ target = 'win32-x64'; archive = $archive; sha256 = (Get-Sha256 (Join-Path $bundle $archive)); runtimeCertified = $true })
    }
    $bundle
}

# The publisher keeps its scratch files in the system temporary directory;
# point that under the work directory so the tests write nowhere else.
$publisherTemp = Join-Path $WorkDirectory 'temp'
New-Item -ItemType Directory -Path $publisherTemp | Out-Null

function Invoke-Publisher([string[]] $Arguments) {
    $saved = $env:TMP, $env:TEMP
    $env:TMP = $env:TEMP = $publisherTemp
    try {
        $output = & pwsh -NoProfile -File $publisher @Arguments -SourceRoot $sourceRoot 2>&1
    }
    finally {
        $env:TMP, $env:TEMP = $saved
    }
    [pscustomobject]@{ Status = $LASTEXITCODE; Output = ($output | ForEach-Object { "$_" }) -join "`n" }
}

$failures = [System.Collections.Generic.List[string]]::new()
function Test-Case([string] $Name, [scriptblock] $Body) {
    try {
        & $Body
        Write-Host "ok   $Name"
    }
    catch {
        Write-Host "FAIL $Name`: $($_.Exception.Message)"
        $failures.Add($Name)
    }
}
function Assert-True([bool] $Condition, [string] $Message) {
    if (-not $Condition) { throw $Message }
}
function Assert-Verify([string] $Bundle, [string] $Expect, [string] $BundleVersion = $version) {
    $result = Invoke-Publisher @('-VerifyOnly', '-Directory', $Bundle, '-Version', $BundleVersion, '-Sha', $sourceSha)
    if ($Expect -eq 'ok') {
        Assert-True ($result.Status -eq 0) "expected success, got $($result.Status): $($result.Output)"
    }
    else {
        Assert-True ($result.Status -eq 1) "expected failure, got $($result.Status): $($result.Output)"
        Assert-True ($result.Output -match [regex]::Escape($Expect)) "expected '$Expect' in: $($result.Output)"
    }
}

# --- Bundle verification ---------------------------------------------------

Test-Case 'good bundle verifies' {
    Assert-Verify (New-Bundle 'good') 'ok'
}
Test-Case 'missing asset is refused' {
    $bundle = New-Bundle 'missing'
    Remove-Item -LiteralPath (Join-Path $bundle 'install.ps1')
    Assert-Verify $bundle 'missing: install.ps1'
}
Test-Case 'extra asset is refused' {
    $bundle = New-Bundle 'extra'
    Set-Content -LiteralPath (Join-Path $bundle 'notes.txt') -Value 'extra'
    Assert-Verify $bundle 'unexpected: notes.txt'
}
Test-Case 'tampered Explorer launcher is refused' {
    $bundle = New-Bundle 'tampered-explorer'
    Add-Content -LiteralPath (Join-Path $bundle 'xllock-explorer.exe') -Value 'tampered'
    Assert-Verify $bundle 'SHA256SUMS does not match'
}
Test-Case 'checksum mismatch is refused' {
    $bundle = New-Bundle 'checksum'
    Add-Content -LiteralPath (Join-Path $bundle 'install.ps1') -Value 'tampered'
    Assert-Verify $bundle 'SHA256SUMS does not match'
}
Test-Case 'manifest archive checksum mismatch is refused' {
    $bundle = New-Bundle 'manifest-checksum'
    $manifest = Get-Content -LiteralPath (Join-Path $bundle 'release-manifest.json') -Raw | ConvertFrom-Json -AsHashtable
    $manifest.targets[0].sha256 = '0' * 64
    Write-Manifest $bundle $manifest
    Assert-Verify $bundle 'Release archive checksum mismatch'
}
Test-Case 'installer differing from source is refused' {
    $bundle = New-Bundle 'installer'
    Set-Content -LiteralPath (Join-Path $bundle 'install.ps1') -Value 'other installer' -NoNewline
    $archive = "xllock-$version-win32-x64.tar.gz"
    Write-Checksums $bundle @($archive, 'install.ps1', 'xllock-explorer.exe')
    Assert-Verify $bundle 'Installer install.ps1 differs from source'
}
Test-Case 'archive with other contents is refused' {
    $bundle = New-Bundle 'archive-contents'
    $stage = Join-Path $WorkDirectory 'archive-contents-stage'
    Set-Content -LiteralPath (Join-Path $stage 'xllock-test-child.exe') -Value 'not shipped' -NoNewline
    $archive = "xllock-$version-win32-x64.tar.gz"
    & $tar -czf (Join-Path $bundle $archive) -C $stage 'xllock.exe' 'LICENSE.md' 'xllock-test-child.exe'
    Write-Checksums $bundle @($archive, 'install.ps1', 'xllock-explorer.exe')
    $manifest = Get-Content -LiteralPath (Join-Path $bundle 'release-manifest.json') -Raw | ConvertFrom-Json -AsHashtable
    $manifest.targets[0].sha256 = Get-Sha256 (Join-Path $bundle $archive)
    Write-Manifest $bundle $manifest
    Assert-Verify $bundle 'expected exactly'
}
Test-Case 'bundle of another version is refused' {
    Assert-Verify (New-Bundle 'other-version' '0.2.0') 'missing: xllock-0.1.0-win32-x64.tar.gz'
}
Test-Case 'manifest of another source commit is refused' {
    $bundle = New-Bundle 'other-source'
    $manifest = Get-Content -LiteralPath (Join-Path $bundle 'release-manifest.json') -Raw | ConvertFrom-Json -AsHashtable
    $manifest.sourceRevision = 'c' * 40
    Write-Manifest $bundle $manifest
    Assert-Verify $bundle 'is not the source commit'
}
Test-Case 'tag that does not match the bundle version is refused' {
    $bundle = New-Bundle 'tag-mismatch'
    $result = Invoke-Publisher @('-Directory', $bundle, '-Sha', $sourceSha, '-Repository', $repository, '-Tag', 'v0.2.0',
        '-Gh', 'does-not-exist')
    Assert-True ($result.Status -eq 1) "expected failure, got $($result.Status)"
    Assert-True ($result.Output -match 'missing: xllock-0\.2\.0-win32-x64\.tar\.gz') "unexpected output: $($result.Output)"
}
Test-Case 'prerelease tag is refused' {
    $bundle = New-Bundle 'prerelease'
    $result = Invoke-Publisher @('-Directory', $bundle, '-Sha', $sourceSha, '-Repository', $repository, '-Tag', 'v0.1.0-rc.1')
    Assert-True ($result.Status -eq 1 -and $result.Output -match 'not a stable vX.Y.Z tag') "unexpected: $($result.Output)"
}

# The fake gh below is a .ps1; a real gh is an executable, which takes the
# other branch of the command assembly. where.exe stands in for one: it
# starts, rejects the arguments, and exits non-zero.
Test-Case 'an executable gh is started with separate arguments' {
    $bundle = New-Bundle 'executable-gh'
    $result = Invoke-Publisher @('-Directory', $bundle, '-Sha', $sourceSha, '-Repository', $repository, '-Tag', $tag,
        '-Gh', (Join-Path $env:SystemRoot 'System32\where.exe'))
    Assert-True ($result.Status -eq 1) "expected failure, got $($result.Status)"
    Assert-True ($result.Output -match 'gh api \S+ failed' -and $result.Output -notmatch 'trying to start process') "unexpected: $($result.Output)"
}

# --- GitHub flow against a fake gh -----------------------------------------
# Port of darty's test/release/complete-github-release.test.ts.

$fakeGh = Join-Path $WorkDirectory 'fake-gh.ps1'
Set-Content -LiteralPath $fakeGh -Value @'
$ErrorActionPreference = 'Stop'
$root = $env:FAKE_GH_ROOT
$statePath = Join-Path $root 'state.json'
$remote = Join-Path $root 'remote'
$state = Get-Content -LiteralPath $statePath -Raw | ConvertFrom-Json -AsHashtable
Add-Content -LiteralPath (Join-Path $root 'calls.jsonl') -Value (ConvertTo-Json -Compress -InputObject @($args))
function Save { $state | ConvertTo-Json | Set-Content -LiteralPath $statePath }
function Fail([string] $Message) { [Console]::Error.WriteLine($Message); exit 1 }
if ($args[0] -eq 'api') { if ($state.movedTag) { 'b' * 40 } else { $state.sha }; exit 0 }
switch ($args[1]) {
    'view' {
        if ($state.uncertain) { Fail 'HTTP 401: authentication failed' }
        if (-not $state.exists) { Fail 'release not found' }
        $names = @(Get-ChildItem -LiteralPath $remote | Sort-Object Name | ForEach-Object { @{ name = $_.Name } })
        ConvertTo-Json -Depth 4 -InputObject @{
            tagName = $state.tag; isDraft = $state.draft; isPrerelease = $false; name = $state.tag
            body = 'Release notes'; url = "https://github.com/example/xllock/releases/tag/$($state.tag)"; assets = $names
        }
    }
    'create' { $state.exists = $true; $state.draft = $true; Save }
    'upload' {
        foreach ($path in $args[5..($args.Count - 1)]) {
            $name = Split-Path -Leaf $path
            if (Test-Path -LiteralPath (Join-Path $remote $name)) { [Console]::Error.WriteLine('Attempted asset overwrite'); exit 3 }
            Copy-Item -LiteralPath $path -Destination $remote
            if ($state.failUpload) { Fail 'upload interrupted' }
        }
    }
    'download' {
        $destination = $args[[array]::IndexOf($args, '--dir') + 1]
        foreach ($file in Get-ChildItem -LiteralPath $remote) {
            if ($state.corruptDownload) { Set-Content -LiteralPath (Join-Path $destination $file.Name) -Value 'corrupt' }
            else { Copy-Item -LiteralPath $file.FullName -Destination $destination }
        }
    }
    'edit' { $state.draft = $false; Save }
    default { Fail "Unexpected gh call $($args -join ' ')" }
}
exit 0
'@

$script:fixtureIndex = 0
# mode: absent (no release), partial (draft holding the archive), published.
function New-Remote([string] $Mode) {
    $script:fixtureIndex++
    $root = Join-Path $WorkDirectory "gh-$script:fixtureIndex"
    $bundle = New-Bundle "gh-$script:fixtureIndex-bundle"
    New-Item -ItemType Directory -Path (Join-Path $root 'remote') | Out-Null
    $assets = @("xllock-$version-win32-x64.tar.gz", 'install.ps1', 'xllock-explorer.exe', 'SHA256SUMS', 'release-manifest.json')
    if ($Mode -eq 'published') { foreach ($a in $assets) { Copy-Item -LiteralPath (Join-Path $bundle $a) -Destination (Join-Path $root 'remote') } }
    if ($Mode -eq 'partial') { Copy-Item -LiteralPath (Join-Path $bundle $assets[0]) -Destination (Join-Path $root 'remote') }
    $remote = [pscustomobject]@{ Root = $root; Bundle = $bundle; Assets = $assets }
    Set-RemoteState $remote @{
        exists = $Mode -ne 'absent'; draft = $Mode -ne 'published'; failUpload = $false; corruptDownload = $false
        uncertain = $false; movedTag = $false; sha = $sourceSha; tag = $tag
    }
    $remote
}
function Get-RemoteState($Remote) { Get-Content -LiteralPath (Join-Path $Remote.Root 'state.json') -Raw | ConvertFrom-Json -AsHashtable }
function Set-RemoteState($Remote, [hashtable] $State) { $State | ConvertTo-Json | Set-Content -LiteralPath (Join-Path $Remote.Root 'state.json') }
function Update-RemoteState($Remote, [hashtable] $Changes) {
    $state = Get-RemoteState $Remote
    foreach ($key in $Changes.Keys) { $state[$key] = $Changes[$key] }
    Set-RemoteState $Remote $state
}
function Get-Calls($Remote) {
    $path = Join-Path $Remote.Root 'calls.jsonl'
    if (-not (Test-Path -LiteralPath $path)) { return }
    # One pipeline object per call, each an array of its arguments.
    foreach ($line in Get-Content -LiteralPath $path) { , [string[]] ($line | ConvertFrom-Json -NoEnumerate) }
}
function Clear-Calls($Remote) { Remove-Item -LiteralPath (Join-Path $Remote.Root 'calls.jsonl') -ErrorAction SilentlyContinue }
function Get-RemoteNames($Remote) { @(Get-ChildItem -LiteralPath (Join-Path $Remote.Root 'remote') | ForEach-Object Name | Sort-Object) }
function Invoke-Release($Remote) {
    $env:FAKE_GH_ROOT = $Remote.Root
    Invoke-Publisher @('-Directory', $Remote.Bundle, '-Sha', $sourceSha, '-Repository', $repository, '-Tag', $tag,
        '-Gh', $fakeGh)
}
function Test-Mutated($Remote) {
    [bool] @(Get-Calls $Remote | Where-Object { $_[0] -eq 'release' -and $_[1] -in 'create', 'edit', 'upload' }).Count
}

Test-Case 'uploads and downloads every asset before publishing the draft' {
    $remote = New-Remote 'absent'
    $result = Invoke-Release $remote
    Assert-True ($result.Status -eq 0 -and $result.Output -match '^published: ') "unexpected: $($result.Output)"
    Assert-True (-not (Get-RemoteState $remote).draft) 'release stayed a draft'
    Assert-True ((Get-RemoteNames $remote) -join ',' -ceq (($remote.Assets | Sort-Object) -join ',')) 'remote inventory differs'
    $calls = Get-Calls $remote
    $create = @($calls | Where-Object { $_[1] -eq 'create' })[0]
    Assert-True ($create -contains '--draft') 'release was not created as a draft'
    $sequence = @($calls | ForEach-Object { $_[1] })
    Assert-True ([array]::IndexOf($sequence, 'download') -lt [array]::IndexOf($sequence, 'edit')) 'published before downloading'
    Assert-True (@($calls | ForEach-Object { $_ } | Where-Object { $_ -eq '--clobber' }).Count -eq 0) 'used --clobber'
}
Test-Case 'resumes an interrupted upload without replacing existing assets' {
    $remote = New-Remote 'partial'
    Update-RemoteState $remote @{ failUpload = $true }
    $result = Invoke-Release $remote
    Assert-True ($result.Status -eq 1 -and $result.Output -match 'upload interrupted') "unexpected: $($result.Output)"
    Assert-True ((Get-RemoteState $remote).draft) 'draft was published after a failed upload'
    $existing = Get-RemoteNames $remote
    Update-RemoteState $remote @{ failUpload = $false }
    Clear-Calls $remote
    $result = Invoke-Release $remote
    Assert-True ($result.Status -eq 0) "resume failed: $($result.Output)"
    Assert-True (-not (Get-RemoteState $remote).draft) 'release stayed a draft'
    Assert-True ((Get-RemoteNames $remote).Count -eq $remote.Assets.Count) 'remote inventory incomplete'
    $upload = @(Get-Calls $remote | Where-Object { $_[1] -eq 'upload' })[0]
    $uploaded = @($upload[5..($upload.Count - 1)] | ForEach-Object { Split-Path -Leaf $_ })
    foreach ($name in $existing) { Assert-True ($uploaded -notcontains $name) "re-uploaded $name" }
}
Test-Case 'verifies a published release without any mutation' {
    $remote = New-Remote 'published'
    $result = Invoke-Release $remote
    Assert-True ($result.Status -eq 0 -and $result.Output -match '^verified-or-resumed: ') "unexpected: $($result.Output)"
    Assert-True (-not (Test-Mutated $remote)) 'mutated a published release'
}
Test-Case 'rejects differing remote bytes and preserves the draft' {
    $remote = New-Remote 'partial'
    Update-RemoteState $remote @{ corruptDownload = $true }
    $result = Invoke-Release $remote
    Assert-True ($result.Status -eq 1 -and $result.Output -match 'differs from the certified bundle') "unexpected: $($result.Output)"
    Assert-True ((Get-RemoteState $remote).draft) 'draft was published'
    Assert-True (-not @(Get-Calls $remote | Where-Object { $_[1] -in 'edit', 'upload' }).Count) 'mutated the draft'
}
Test-Case 'does not repair an incomplete published release' {
    $remote = New-Remote 'partial'
    Update-RemoteState $remote @{ draft = $false }
    $result = Invoke-Release $remote
    Assert-True ($result.Status -eq 1 -and $result.Output -match 'missing required assets') "unexpected: $($result.Output)"
    Assert-True (-not (Test-Mutated $remote)) 'mutated a published release'
}
Test-Case 'rejects unexpected assets without changing them' {
    $remote = New-Remote 'partial'
    Set-Content -LiteralPath (Join-Path $remote.Root 'remote/unexpected.txt') -Value 'keep' -NoNewline
    $result = Invoke-Release $remote
    Assert-True ($result.Status -eq 1 -and $result.Output -match 'Unexpected release assets') "unexpected: $($result.Output)"
    Assert-True ((Get-Content -LiteralPath (Join-Path $remote.Root 'remote/unexpected.txt') -Raw) -ceq 'keep') 'changed the unexpected asset'
}
Test-Case 'fails closed on an uncertain lookup' {
    $remote = New-Remote 'absent'
    Update-RemoteState $remote @{ uncertain = $true }
    $result = Invoke-Release $remote
    Assert-True ($result.Status -eq 1 -and $result.Output -match 'Could not inspect') "unexpected: $($result.Output)"
    Assert-True (-not @(Get-Calls $remote | Where-Object { $_[1] -eq 'create' }).Count) 'created a release'
}
Test-Case 'rejects a moved tag before release creation' {
    $remote = New-Remote 'absent'
    Update-RemoteState $remote @{ movedTag = $true }
    $result = Invoke-Release $remote
    Assert-True ($result.Status -eq 1 -and $result.Output -match 'no longer identifies') "unexpected: $($result.Output)"
    Assert-True (@(Get-Calls $remote).Count -eq 1) 'made calls after the tag check'
}

Remove-Item Env:FAKE_GH_ROOT -ErrorAction SilentlyContinue
if ($failures.Count -gt 0) {
    Write-Host "$($failures.Count) case(s) failed."
    exit 1
}
Write-Host 'All cases passed.'
