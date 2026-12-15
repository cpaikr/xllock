# Exercise the assembled download, including its embedded assets. No account
# paths or shell registration: the .NET Framework host supplies a scratch bin.
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string] $Launcher,
    [Parameter(Mandatory)][string] $Cli
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
$root = [IO.Path]::GetFullPath((Join-Path $PSScriptRoot '../..'))
$dir = Join-Path $root ".tmp/bootstrap/$([Guid]::NewGuid().ToString('N'))"
$null = [IO.Directory]::CreateDirectory($dir)
$test = Join-Path $dir 'BootstrapTests.exe'
$csc = Join-Path $env:WINDIR 'Microsoft.NET\Framework64\v4.0.30319\csc.exe'
& $csc /nologo /platform:x64 /warnaserror+ /codepage:65001 /reference:System.Web.Extensions.dll,System.Drawing.dll `
    "/out:$test" "$PSScriptRoot\BootstrapTests.cs"
if ($LASTEXITCODE -ne 0) { throw 'Could not compile standalone installation tests.' }
& $test (Resolve-Path -LiteralPath $Launcher).ProviderPath (Resolve-Path -LiteralPath $Cli).ProviderPath "$root\explorer\xllock.ico"
if ($LASTEXITCODE -ne 0) { throw "Standalone installation tests failed under $dir." }
