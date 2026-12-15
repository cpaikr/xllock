# Compile the fake registry tests separately. They never modify HKCU.
[CmdletBinding()]
param([string] $BinDirectory)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
$root = [IO.Path]::GetFullPath((Join-Path $PSScriptRoot '..'))
$directory = Join-Path $root ".tmp/registration/$([Guid]::NewGuid().ToString('N'))"
$null = [IO.Directory]::CreateDirectory($directory)
$test = Join-Path $directory 'RegistrationTests.exe'
$csc = Join-Path $env:WINDIR 'Microsoft.NET\Framework64\v4.0.30319\csc.exe'
& $csc /nologo /platform:x64 /warnaserror+ /codepage:65001 /reference:System.Windows.Forms.dll,System.Drawing.dll `
    "/out:$test" "$root\explorer\Registration.cs" "$root\explorer\Settings.cs" "$root\explorer\tests\RegistrationTests.cs"
if ($LASTEXITCODE -ne 0) { throw 'Could not compile registration tests.' }
if ($BinDirectory) { & $test (Resolve-Path -LiteralPath $BinDirectory).ProviderPath }
else { & $test }
if ($LASTEXITCODE -ne 0) { throw 'Registration tests failed.' }
