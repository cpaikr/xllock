# Compile only the production sources. The desktop .NET Framework compiler
# ships on the Windows build host and needs no SDK or package restore.
[CmdletBinding()]
param([Parameter(Mandatory)][string] $OutputPath)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
$csc = Join-Path $env:WINDIR 'Microsoft.NET\Framework64\v4.0.30319\csc.exe'
$sources = @(Get-ChildItem -LiteralPath (Join-Path $PSScriptRoot '../explorer') -File -Filter '*.cs' |
        Sort-Object Name | ForEach-Object FullName)
$destination = [IO.Path]::GetFullPath($OutputPath)
$null = [IO.Directory]::CreateDirectory([IO.Path]::GetDirectoryName($destination))
& $csc /nologo /target:winexe /platform:x64 /optimize+ /warnaserror+ /codepage:65001 `
    /reference:System.Windows.Forms.dll,System.Drawing.dll,System.Web.Extensions.dll,Microsoft.CSharp.dll `
    "/out:$destination" @sources
if ($LASTEXITCODE -ne 0) { throw "Explorer build failed with exit code $LASTEXITCODE." }
