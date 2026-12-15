# Run the real launcher and CLI protocol with a fake desktop, no Excel or HKCU.
[CmdletBinding()]
param([string] $BinDirectory = 'target/debug')
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
$root = [IO.Path]::GetFullPath((Join-Path $PSScriptRoot '../..'))
$dir = Join-Path $root ".tmp/manual/ui-$([Guid]::NewGuid().ToString('N'))"
$null = [IO.Directory]::CreateDirectory($dir)
Copy-Item -LiteralPath (Join-Path $BinDirectory 'xllock.exe') -Destination $dir
$csc = Join-Path $env:WINDIR 'Microsoft.NET\Framework64\v4.0.30319\csc.exe'
$test = Join-Path $dir 'UiTests.exe'
& $csc /nologo /platform:x64 /warnaserror+ /codepage:65001 /main:UiTests /reference:System.Windows.Forms.dll,System.Drawing.dll,System.Web.Extensions.dll,Microsoft.CSharp.dll `
    "/out:$test" "$root\explorer\*.cs" "$PSScriptRoot\UiTests.cs"
if ($LASTEXITCODE -ne 0) { throw 'Could not compile UI tests.' }
& $test
if ($LASTEXITCODE -ne 0) { throw 'UI tests failed.' }
