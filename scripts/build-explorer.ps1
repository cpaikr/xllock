# Compile only the production sources. The desktop .NET Framework compiler
# ships on the Windows build host and needs no SDK or package restore.
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string] $OutputPath,
    [string] $Cli = (Join-Path $PSScriptRoot '../target/debug/xllock.exe')
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
$csc = Join-Path $env:WINDIR 'Microsoft.NET\Framework64\v4.0.30319\csc.exe'
$sources = @(Get-ChildItem -LiteralPath (Join-Path $PSScriptRoot '../explorer') -File -Filter '*.cs' |
        Sort-Object Name | ForEach-Object FullName)
$destination = [IO.Path]::GetFullPath($OutputPath)
$null = [IO.Directory]::CreateDirectory([IO.Path]::GetDirectoryName($destination))
$Cli = (Resolve-Path -LiteralPath $Cli).ProviderPath
$license = (Resolve-Path -LiteralPath (Join-Path $PSScriptRoot '../LICENSE.md')).ProviderPath
$icon = (Resolve-Path -LiteralPath (Join-Path $PSScriptRoot '../explorer/xllock.ico')).ProviderPath
$reported = & $Cli --version
if ($LASTEXITCODE -or $reported -cnotmatch '^xllock (\d+\.\d+\.\d+)$') { throw "Unexpected CLI version: $reported" }
$version = $Matches[1]
$digest = (Get-FileHash -LiteralPath $Cli).Hash.ToLowerInvariant()
$temp = [IO.Directory]::CreateDirectory((Join-Path $PSScriptRoot '../.tmp/explorer-build'))
$metadata = Join-Path $temp.FullName "$([guid]::NewGuid()).cs"
try {
    [IO.File]::WriteAllText($metadata, @"
using System.Reflection;
[assembly: AssemblyVersion("$version")]
[assembly: AssemblyMetadata("CliSha256", "$digest")]
"@)
    & $csc /nologo /target:winexe /platform:x64 /optimize+ /warnaserror+ /codepage:65001 `
        /reference:System.Windows.Forms.dll,System.Drawing.dll,System.Web.Extensions.dll,Microsoft.CSharp.dll `
        "/win32icon:$icon" "/resource:$Cli,xllock.exe" "/resource:$license,LICENSE.md" `
        "/out:$destination" $metadata @sources
    if ($LASTEXITCODE -ne 0) { throw "Explorer build failed with exit code $LASTEXITCODE." }
}
finally {
    [IO.File]::Delete($metadata)
}
