# SPDX-License-Identifier: Apache-2.0
# Writes sector patterns on a dedicated 2 TiB + 32 MiB, 512-byte-sector RAW namespace.
param(
    [Parameter(Mandatory)][switch]$WriteTestDisk,
    [Parameter(Mandatory)][uint32]$DiskNumber,
    [Parameter(Mandatory)][string]$ExpectedSubsystemNqn
)
$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot 'scsi_passthrough.ps1')
$disk = Get-Disk -Number $DiskNumber
$target = Get-ItemProperty 'HKLM:\Software\NVMeoFProbe'
if (!$WriteTestDisk -or $disk.IsBoot -or $disk.IsSystem -or $disk.PartitionStyle -ne 'RAW' -or
    $disk.FriendlyName -ne 'NVMeoFND TCP REMOTE LUN' -or $disk.Size -ne 2199056809984 -or
    $disk.LogicalSectorSize -ne 512 -or $target.TargetNqn -cne $ExpectedSubsystemNqn) {
    throw 'The selected disk and configured target must match the dedicated test namespace.'
}

function Test-Capacity([int]$CdbSize, [int]$Allocation, [string]$Expected) {
    $cdb = [byte[]]::new($CdbSize)
    $cdb[0] = 0x25
    if ($CdbSize -eq 16) {
        $cdb[0] = 0x9e
        $cdb[1] = 0x10
        $cdb[13] = $Allocation
    }
    $buffer = [byte[]]::new(32)
    [uint32]$transferred = 0
    $status = [NvmeofScsi]::Execute($DiskNumber, $cdb, $buffer, $true, [ref]$transferred)
    if ($status -ne 'ScsiStatus=0x00' -or $transferred -ne $Allocation -or
        ![BitConverter]::ToString($buffer, 0, $Allocation).StartsWith($Expected)) {
        throw "Unexpected READ CAPACITY($CdbSize) result for $Allocation bytes"
    }
}

function Test-Blocks([uint64]$Lba, [int]$Count, [byte]$Seed, [int]$CdbSize, [bool]$Write,
                     [bool]$ExpectRangeError = $false) {
    $cdb = [byte[]]::new($CdbSize)
    $cdb[1] = 8 # FUA
    if ($CdbSize -eq 12) {
        $cdb[0] = if ($Write) { 0xaa } else { 0xa8 }
        $addressEnd = 5
        $cdb[9] = $Count
    } else {
        $cdb[0] = if ($Write) { 0x8a } else { 0x88 }
        $addressEnd = 9
        $cdb[13] = $Count
    }
    $address = $Lba
    for ($i = $addressEnd; $i -ge 2; $i--) {
        $cdb[$i] = $address -band 255
        $address = $address -shr 8
    }
    $expected = [byte[]]::new($Count * 512)
    for ($i = 0; $i -lt $expected.Length; $i++) {
        $expected[$i] = ($Seed + $i * 31 + ($i -shr 9)) -band 255
    }
    $buffer = [byte[]]::new($expected.Length)
    if ($Write) { $buffer = $expected }
    [uint32]$transferred = 0
    $status = [NvmeofScsi]::Execute($DiskNumber, $cdb, $buffer, !$Write, [ref]$transferred)
    if ($ExpectRangeError) {
        if ($status -ne 'ScsiStatus=0x02') { throw "Expected CHECK CONDITION at LBA $Lba" }
        return
    }
    if ($status -ne 'ScsiStatus=0x00' -or $transferred -ne $expected.Length) {
        throw "LBA $Lba returned $status and $transferred bytes"
    }
    if (!$Write -and [Convert]::ToBase64String($buffer) -ne [Convert]::ToBase64String($expected)) {
        throw "Data mismatch at LBA $Lba"
    }
}

Test-Capacity 10 8 'FF-FF-FF-FF-00-00-02-00'
foreach ($allocation in 12, 16, 32) {
    Test-Capacity 16 $allocation '00-00-00-01-00-00-FF-FF-00-00-02-00'
}
foreach ($write in $true, $false) {
    Test-Blocks 1024 1 21 12 $write
    Test-Blocks 4294968320 1 163 16 $write
    Test-Blocks 4294967295 2 87 16 $write
    Test-Blocks 4295032831 1 203 16 $write
    if ($write) {
        $flush = [byte[]]::new(10)
        $flush[0] = 0x35
        if ([NvmeofScsi]::Send($DiskNumber, $flush) -ne 'ScsiStatus=0x00') { throw 'Flush failed' }
    }
}
Test-Blocks 4295032832 1 0 16 $false $true
Test-Blocks 4295032831 2 0 16 $false $true
"Disk $DiskNumber passed capacity, 12/16-byte CDB, FUA, flush, boundary and range checks."
