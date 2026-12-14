# Build the release assets for one version into target/publish/<version>/,
# then certify them with test-artifact.ps1. Windows x64 only.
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
$installDirectory = Join-Path $repositoryRoot 'scripts/install'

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

    # Only the xllock binary: xllock-test-child is the process tests' child
    # and is never shipped.
    Invoke-NativeCommand -FilePath 'cargo' -ArgumentList @(
        'build', '--release', '--locked', '--package', 'xllock-cli', '--bin', 'xllock'
    )
    $executable = Join-Path $repositoryRoot 'target/release/xllock.exe'

    New-Item -ItemType Directory -Path $publishRoot -Force | Out-Null
    $bundleDirectory = Join-Path $publishRoot ".staging-$([Guid]::NewGuid().ToString('N'))"
    New-Item -ItemType Directory -Path $bundleDirectory | Out-Null
    try {
        # The installer accepts an archive holding exactly xllock.exe.
        $archive = Join-Path $bundleDirectory "xllock-$Version-win-x64.zip"
        Compress-Archive -LiteralPath $executable -DestinationPath $archive -CompressionLevel Optimal

        $hash = (Get-FileHash -LiteralPath $archive -Algorithm SHA256).Hash.ToLowerInvariant()
        [System.IO.File]::WriteAllLines(
            (Join-Path $bundleDirectory 'SHA256SUMS.txt'),
            [string[]] @("$hash  $([System.IO.Path]::GetFileName($archive))"),
            [System.Text.UTF8Encoding]::new($false)
        )

        # Ship the installers with the release so a consumer needs no checkout.
        foreach ($installerName in 'install.ps1', 'verify-windows-install.ps1') {
            Copy-Item -LiteralPath (Join-Path $installDirectory $installerName) -Destination $bundleDirectory
        }

        & (Join-Path $PSScriptRoot 'test-artifact.ps1') -ReleaseDirectory $bundleDirectory -Version $Version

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
