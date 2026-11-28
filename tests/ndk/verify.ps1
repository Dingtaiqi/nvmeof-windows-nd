# SPDX-License-Identifier: Apache-2.0
# Run in an isolated VM after installing the provider fixture. Uses its RAW RAM disk.
param(
    [Parameter(Mandatory)][string]$ScsiHelper,
    [Parameter(Mandatory)][ValidatePattern('^[D-Z]$')][string]$DriveLetter
)
$ErrorActionPreference = 'Stop'
. $ScsiHelper
$disk = @(Get-Disk | Where-Object {
    $_.FriendlyName -eq 'NVMeoFND NDK FIXTURE LUN' -and $_.SerialNumber -eq 'NDK-REGRESSION-00001'
})
if ($disk.Count -ne 1 -or $disk[0].Size -ne 48MB -or $disk[0].PartitionStyle -ne 'RAW' -or
    $disk[0].IsSystem -or $disk[0].IsBoot -or $disk[0].LogicalSectorSize -ne 512) {
    throw 'Expected one fresh 48 MiB NDK provider fixture.'
}
if (Get-PSDrive -Name $DriveLetter -ErrorAction SilentlyContinue) { throw 'Drive letter already in use.' }
$disk = $disk[0]
$k = 'HKLM:\SYSTEM\CurrentControlSet\Services\nvmeofndkqa\Parameters'
$cm = Get-ItemProperty $k
if ($cm.TraceNdkReplyRequired -ne 32 -or $cm.TraceNdkReplySize -ne 32 -or
    $cm.TraceNdkReplyFormat -ne 0 -or $cm.TraceNdkReplyDepth -ne 8) {
    throw 'Unexpected simulated connection reply size or queue depth.'
}
function Get-Hash([byte[]]$data) {
    $sha = [Security.Cryptography.SHA256]::Create()
    try { [BitConverter]::ToString($sha.ComputeHash($data)).Replace('-','') } finally { $sha.Dispose() }
}
[byte[]]$sent = New-Object byte[] (128KB)
[byte[]]$read = New-Object byte[] $sent.Length
[Random]::new(9197).NextBytes($sent)
$digest = Get-Hash $sent
[uint32]$bytes = 0
$status = [NvmeofScsi]::Blocks($disk.Number, 2048, $sent, $true, $true, [ref]$bytes)
if ($status -ne 'ScsiStatus=0x00' -or $bytes -ne $sent.Length) { throw "FUA write $status, $bytes bytes" }
$status = [NvmeofScsi]::Send($disk.Number, [byte[]]@(0x35,0,0,0,0,0,0,0,0,0))
if ($status -ne 'ScsiStatus=0x00') { throw "Flush $status" }
$status = [NvmeofScsi]::Blocks($disk.Number, 2048, $read, $false, $false, [ref]$bytes)
if ($status -ne 'ScsiStatus=0x00' -or $bytes -ne $read.Length -or (Get-Hash $read) -ne $digest) {
    throw "Readback $status, $bytes bytes"
}
"FUA + Flush + 128 KiB readback SHA256=$digest"
[void](New-ItemProperty -Path $k -Name CorruptNextRead -PropertyType DWord -Value 1 -Force)
$status = [NvmeofScsi]::Blocks($disk.Number, 2048, $read, $false, $false, [ref]$bytes)
if ($status -ne 'ScsiStatus=0x02') { throw "Malformed CQE returned $status" }
$limit = (Get-Date).AddSeconds(40)
do {
    Start-Sleep -Milliseconds 250
    $r = Get-ItemProperty $k
} until ($r.TraceControllerReopens -ge 1 -or (Get-Date) -gt $limit)
if ($r.TraceControllerReopens -lt 1 -or $r.TraceControllerReopenStatus -ne 0) {
    throw 'Controller recovery failed.'
}
$status = [NvmeofScsi]::Blocks($disk.Number, 2048, $read, $false, $false, [ref]$bytes)
if ($status -ne 'ScsiStatus=0x00' -or (Get-Hash $read) -ne $digest) { throw 'Recovered read failed.' }
"Malformed CQE returned CHECK CONDITION. Controller reopens=$($r.TraceControllerReopens). Recovered SHA256=$digest"
Set-Disk -Number $disk.Number -IsOffline $false
Set-Disk -Number $disk.Number -IsReadOnly $false
Initialize-Disk -Number $disk.Number -PartitionStyle GPT
$part = New-Partition -DiskNumber $disk.Number -UseMaximumSize -DriveLetter $DriveLetter
$part | Format-Volume -FileSystem NTFS -NewFileSystemLabel NDKFIXTURE -Confirm:$false | Out-Null
$file = Join-Path ($DriveLetter + ':\') 'verify.bin'
$stream = [IO.File]::Open($file, [IO.FileMode]::Create, [IO.FileAccess]::Write, [IO.FileShare]::None)
try { $stream.Write($sent, 0, $sent.Length); $stream.Flush($true) } finally { $stream.Dispose() }
if ((Get-FileHash $file).Hash -ne $digest) { throw 'NTFS readback mismatch.' }
"GPT / NTFS / file Flush(true) SHA256=$digest"
