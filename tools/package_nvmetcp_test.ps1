# SPDX-FileCopyrightText: 2026 Dingtaiqi
# SPDX-License-Identifier: Apache-2.0
# Build a PnP package for an isolated Windows driver test VM.

param(
    [Parameter(Mandatory)][string] $DriverBinary,
    [Parameter(Mandatory)][string] $OutputDirectory,
    [Parameter(Mandatory)][ValidatePattern('^[A-Fa-f0-9]{40}$')][string] $CertificateThumbprint,
    [ValidateSet('tcp','rdma','ndkqa')][string] $Transport = 'tcp',
    [string] $WdkRoot = $(if ($env:ND_WDK_ROOT) { $env:ND_WDK_ROOT } else { "${env:ProgramFiles(x86)}\Windows Kits\10" }),
    [string] $WdkVersion = $(if ($env:ND_WDK_VERSION) { $env:ND_WDK_VERSION } else { '10.0.26100.0' })
)

$ErrorActionPreference = 'Stop'
$sign = Join-Path $WdkRoot "bin\$WdkVersion\x64\signtool.exe"
$infToCat = Join-Path $WdkRoot "bin\$WdkVersion\x86\Inf2Cat.exe"
$cert = Get-Item -LiteralPath "Cert:\CurrentUser\My\$CertificateThumbprint"
if (-not $cert.HasPrivateKey) {
    throw 'The selected certificate must have a local private key.'
}
foreach ($item in @($sign, $infToCat, $DriverBinary)) {
    if (-not (Test-Path -LiteralPath $item -PathType Leaf)) {
        throw "Required input is missing at $item"
    }
}

$out = (New-Item -ItemType Directory -Path $OutputDirectory).FullName
$native = $Transport -eq 'rdma'
$sysName = if ($native) { 'nvmeofrdma' } else { 'nvmeofnd2' }
$infName = if ($native) { 'nvmeofrdma' } else { 'nvmeofndi2' }
$sys = Join-Path $out "$sysName.sys"
$cat = Join-Path $out "$infName.cat"
if ($Transport -eq 'ndkqa') {
    if ([IO.Path]::GetFileName($DriverBinary) -ne 'nvmeofndkqa.sys') { throw 'Expected the test fixture binary.' }
    $sys = Join-Path $out 'nvmeofndkqa.sys'
    $cat = Join-Path $out 'nvmeofndkqa.cat'
    $template = Get-Content -Raw -LiteralPath (Join-Path $PSScriptRoot '..\src\driver\nvmeofrdma.inf')
    $template.Replace('nvmeofrdma','nvmeofndkqa').Replace('Nvmeofrdma','Nvmeofndkqa').Replace('native NDK StorPort adapter','NDK provider test fixture') |
        Set-Content -LiteralPath (Join-Path $out 'nvmeofndkqa.inf') -Encoding ascii
} else {
    if ([IO.Path]::GetFileNameWithoutExtension($DriverBinary) -eq 'nvmeofndkqa') { throw 'Select the ndkqa test transport for fixture binaries.' }
    Copy-Item -LiteralPath (Join-Path $PSScriptRoot "..\src\driver\$infName.inf") -Destination $out
}
Copy-Item -LiteralPath $DriverBinary -Destination $sys

& $sign sign /fd sha256 /sha1 $cert.Thumbprint $sys
if ($LASTEXITCODE -ne 0) { throw 'Driver binary signing failed.' }
& $infToCat "/driver:$out" /os:Server2025_X64,10_GE_X64 /uselocaltime
if ($LASTEXITCODE -ne 0) { throw 'Catalog generation failed.' }
& $sign sign /fd sha256 /sha1 $cert.Thumbprint $cat
if ($LASTEXITCODE -ne 0) { throw 'Catalog signing failed.' }
[void](Export-Certificate -Cert $cert -FilePath (Join-Path $out "nvme$Transport-test.cer"))
Get-ChildItem -LiteralPath $out
