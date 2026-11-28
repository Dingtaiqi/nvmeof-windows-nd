# SPDX-License-Identifier: Apache-2.0
# Run as administrator in an isolated Windows guest with the --rdma-sim
# miniport installed. The fresh 48 MiB test namespace is formatted as NTFS.
[CmdletBinding()]
param(
    [Parameter(Mandatory)][switch]$InitializeTestDisk,
    [ValidatePattern('^[D-Z]$')][string]$DriveLetter = 'R',
    [string]$FioPath = 'C:\Program Files\fio\fio.exe',
    [Parameter(Mandatory)][string]$ResultDirectory
)
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
. (Join-Path $PSScriptRoot 'scsi_passthrough.ps1')
$registry = 'HKLM:\SYSTEM\CurrentControlSet\Services\nvmeofrdsim\Parameters'
$letter = $DriveLetter.ToUpperInvariant()
$volumePath = $letter + ':\'
if (!$InitializeTestDisk -or !(Test-Path -LiteralPath $FioPath -PathType Leaf)) { throw 'Expected opt-in and fio.exe' }
if (Get-PSDrive $letter -ErrorAction SilentlyContinue) { throw "Drive $letter is already assigned" }
if ((Get-Service nvmeofrdsim).Status -ne 'Running') { throw 'Test miniport must be running' }
$d = @(Get-Disk | Where-Object { $_.FriendlyName -eq 'NVMeoFND RDMA SIM LUN' -and $_.SerialNumber -eq 'NVMEOFRDSIM00000001' })
if ($d.Count -ne 1 -or $d[0].Size -ne 48MB -or $d[0].LogicalSectorSize -ne 512 -or
    $d[0].IsBoot -or $d[0].IsSystem -or $d[0].PartitionStyle -ne 'RAW') { throw 'Expected one fresh test namespace' }
$disk = $d[0]
if (Test-Path -LiteralPath $ResultDirectory) { throw 'Choose a new result directory' }
$out = (New-Item -Type Directory -Path $ResultDirectory).FullName
if ($disk.IsOffline) { Set-Disk -Number $disk.Number -IsOffline $false }
if ($disk.IsReadOnly) { Set-Disk -Number $disk.Number -IsReadOnly $false }
function Get-Trace([string]$Name) {
    return [uint32]((Get-ItemProperty -LiteralPath $registry).$Name)
}
function Test-CacheBarriers {
    # Only called for the newly validated 512-byte RAW simulation, before partitioning.
    $sync = [byte[]]@(0x35,0,0,0,0,0,0,0,0,0)
    function New-Pattern([int]$Length, [int]$Seed) {
        $b = New-Object byte[] $Length
        for ($i=0; $i -lt $b.Length; $i++) { $b[$i] = ($Seed + 37*$i + ($i -shr 8)) -band 255 }
        return ,$b
    }
    function Send-Blocks([uint32]$Lba, [byte[]]$Bytes, [bool]$Write, [bool]$Fua = $false) {
        [uint32]$transferred = 0
        $status = [NvmeofScsi]::Blocks($disk.Number, $Lba, $Bytes, $Write, $Fua, [ref]$transferred)
        if ($status -ne 'ScsiStatus=0x00' -or $transferred -ne $Bytes.Length) {
            throw "Unexpected SCSI completion at LBA $Lba, status $status, transferred $transferred"
        }
    }
    function Check-Blocks([uint32]$Lba, [byte[]]$Expected, [bool]$Fua = $false) {
        $actual = New-Object byte[] $Expected.Length
        Send-Blocks $Lba $actual $false $Fua
        if ([Convert]::ToBase64String($Expected) -ne [Convert]::ToBase64String($actual)) {
            throw "Unexpected data at LBA $Lba, FUA=$Fua"
        }
    }
    function Cycle-TestLink([string]$Switch) {
        $old = Get-Trace 'TraceControllerReopens'
        try {
            New-ItemProperty $registry -Name $Switch -Value 1 -PropertyType DWord -Force | Out-Null
            Start-Sleep -Milliseconds 250
            [uint32]$transferred = 512
            $sector = New-Object byte[] 512
            $beforeFailures = Get-Trace 'SimFailedRwCompletions'
            $status = [NvmeofScsi]::Blocks($disk.Number, 259, $sector, $false, $false, [ref]$transferred)
            if ($status -ne 'ScsiStatus=0x02' -or (Get-Trace 'SimFailedRwCompletions') -le $beforeFailures -or
                (Get-Trace 'SimFailedRwOpcode') -ne 0x28 -or (Get-Trace 'SimFailedRwBytes') -ne 0) {
                throw "$Switch read did not complete with a failed zero-byte SRB"
            }
        } finally {
            New-ItemProperty $registry -Name $Switch -Value 0 -PropertyType DWord -Force | Out-Null
        }
        for ($i=0; $i -lt 60 -and (Get-Trace 'TraceControllerReopens') -le $old; $i++) { Start-Sleep -Milliseconds 200 }
        if ((Get-Trace 'TraceControllerReopens') -le $old) { throw "$Switch recovery timed out" }
    }

    # Fail the second of three 4 KiB commands belonging to one 12 KiB SRB.
    $chunkKey = 'nvmeofnd_chunkkb'
    $oldChunk = (Get-ItemProperty $registry).$chunkKey
    $prefixBase = New-Pattern 12288 8
    $prefixWrite = New-Pattern 12288 123
    Send-Blocks 4096 $prefixBase $true
    try {
        New-ItemProperty $registry -Name $chunkKey -Value 4 -PropertyType DWord -Force | Out-Null
        New-ItemProperty $registry -Name ErrorLbaPlusOne -Value (4096+8+1) -PropertyType DWord -Force | Out-Null
        Start-Sleep -Milliseconds 1200
        foreach ($write in $true,$false) {
            $beforeFailures = Get-Trace 'SimFailedRwCompletions'
            [uint32]$transferred = 0
            $opcode = if ($write) {0x2a} else {0x28}
            $status = [NvmeofScsi]::Blocks($disk.Number, 4096, $prefixWrite, $write, $false, [ref]$transferred)
            if ($status -ne 'ScsiStatus=0x02' -or (Get-Trace 'SimFailedRwCompletions') -le $beforeFailures -or
                (Get-Trace 'SimFailedRwOpcode') -ne $opcode -or (Get-Trace 'SimFailedRwBytes') -ne 4096) {
                throw "Expected one confirmed 4 KiB chunk before the simulated media error, opcode $opcode"
            }
        }
    } finally {
        New-ItemProperty $registry -Name ErrorLbaPlusOne -Value 0 -PropertyType DWord -Force | Out-Null
        if ($null -eq $oldChunk) { Remove-ItemProperty $registry -Name $chunkKey }
        else { New-ItemProperty $registry -Name $chunkKey -Value $oldChunk -PropertyType DWord -Force | Out-Null }
    }
    Start-Sleep -Milliseconds 200
    [Array]::Copy($prefixWrite, 0, $prefixBase, 0, 4096)
    Check-Blocks 4096 $prefixBase

    $baseline = New-Pattern 12288 17
    $farBaseline = New-Pattern 512 18
    Send-Blocks 256 $baseline $true
    Send-Blocks 97024 $farBaseline $true
    if ([NvmeofScsi]::Send($disk.Number, $sync) -ne 'ScsiStatus=0x00') { throw 'Baseline Flush failed' }

    $pending = New-Pattern 3072 41
    Send-Blocks 259 $pending $true
    $overlap = New-Pattern 512 66
    Send-Blocks 261 $overlap $true
    [Array]::Copy($overlap, 0, $pending, 2*512, 512)
    $fuaWrite = New-Pattern 512 90
    Send-Blocks 260 $fuaWrite $true $true
    [Array]::Copy($fuaWrite, 0, $pending, 512, 512)
    $fuaRead = New-Object byte[] 512
    [Array]::Copy($pending, 3*512, $fuaRead, 0, 512)
    Check-Blocks 262 $fuaRead $true
    $farPending = New-Pattern 512 91
    Send-Blocks 97024 $farPending $true
    Cycle-TestLink 'LinkDown'
    Check-Blocks 259 $pending
    Check-Blocks 97024 $farPending

    $powerBefore = Get-Trace 'SimPowerLosses'
    Cycle-TestLink 'PowerLoss'
    $pages = Get-Trace 'SimRestoredPages'
    if ((Get-Trace 'SimPowerLosses') -ne $powerBefore + 1 -or $pages -lt 3) { throw 'Missing dirty-page rollback' }
    [Array]::Copy($fuaWrite, 0, $baseline, 4*512, 512)
    [Array]::Copy($fuaRead, 0, $baseline, 6*512, 512)
    Check-Blocks 256 $baseline
    Check-Blocks 97024 $farBaseline

    # Ordinary writes after recovery become stable at the next successful Flush.
    Send-Blocks 97024 $farPending $true
    if ([NvmeofScsi]::Send($disk.Number, $sync) -ne 'ScsiStatus=0x00') { throw 'Recovery Flush failed' }
    Cycle-TestLink 'PowerLoss'
    if ((Get-Trace 'SimPowerLosses') -ne $powerBefore + 2 -or (Get-Trace 'SimRestoredPages') -ne 0) {
        throw 'Unexpected dirty pages after Flush'
    }
    Check-Blocks 97024 $farPending
    Check-Blocks 256 $baseline
    [pscustomobject]@{ LinkDownRetainedDirtyData=$true; PowerLosses=2; RestoredPages=$pages
        FuaWriteLba=260; FuaReadLba=262; FlushSurvivedPowerLoss=$true; DisconnectedSrbBytes=0; PartialReadSrbBytes=4096; PartialWriteSrbBytes=4096
    } | ConvertTo-Json | Set-Content -LiteralPath (Join-Path $out 'cache-barriers.json')
}


Test-CacheBarriers
Initialize-Disk -Number $disk.Number -PartitionStyle MBR
$part = New-Partition -DiskNumber $disk.Number -UseMaximumSize -DriveLetter $letter
$volume = $part | Format-Volume -FileSystem NTFS -AllocationUnitSize 4096 -NewFileSystemLabel 'RDSIMTEST' -Confirm:$false
if ((Get-Partition -DriveLetter $letter).DiskNumber -ne $disk.Number -or $volume.FileSystemLabel -ne 'RDSIMTEST') { throw 'Volume mismatch' }

function Invoke-FioJob([string]$Name, [string[]]$Options, [int]$TimeoutSeconds = 45) {
    $json = Join-Path $out "$Name.json"
    $argsList = @("--name=$Name",'--filename=verify.bin','--ioengine=windowsaio','--thread=1',
                  '--direct=1','--numjobs=1','--eta=never','--output-format=json', '--bs=4k',
                  '--iodepth=8','--verify_state_save=0','--verify_state_load=0') + $Options + ('--output="' + $json + '"')
    $p = Start-Process -FilePath $FioPath -WindowStyle Hidden -ArgumentList $argsList -WorkingDirectory $volumePath -PassThru
    try {
        if (!$p.WaitForExit($TimeoutSeconds * 1000)) { throw "$Name timed out" }
        # On failed I/O fio can prefix its JSON with human-readable errors.
        $raw = Get-Content -LiteralPath $json -Raw
        $start = [regex]::Match($raw, '(?m)^\{')
        if (!$start.Success) { throw "$Name produced no JSON report" }
        if ($start.Index -gt 0) {
            $raw.Substring(0, $start.Index) | Set-Content (Join-Path $out "$Name.log")
            $raw = $raw.Substring($start.Index)
            [IO.File]::WriteAllText($json, $raw)
        }
        $job = ($raw | ConvertFrom-Json).jobs[0]
        return [pscustomobject]@{ Code=$p.ExitCode; Job=$job }
    } finally {
        if (!$p.HasExited) { $p.Kill(); $p.WaitForExit() }
        $p.Dispose()
    }
}
$verify = @('--size=12M','--rw=write','--verify=crc32c','--verify_pattern=%o','--verify_fatal=1')
$seed = Invoke-FioJob 'seed' ($verify + @('--do_verify=0','--end_fsync=1'))
if ($seed.Code -ne 0 -or $seed.Job.error -or $seed.Job.write.total_ios -ne 3072) { throw 'Seed failed' }
Write-VolumeCache -DriveLetter $letter
$before = Get-Trace 'SimFlushes'
# Windows may elide the volume flush for a write-through disk. Explicitly
# send SYNCHRONIZE CACHE to check the miniport's NVMe Flush completion.
$sync = [byte[]]@(0x35,0,0,0,0,0,0,0,0,0)
$syncStatus = [NvmeofScsi]::Send([int]$disk.Number, $sync)
if ($syncStatus -ne 'ScsiStatus=0x00') { throw "SYNCHRONIZE CACHE returned $syncStatus" }
$after = Get-Trace 'SimFlushes'
if ($after -le $before) { throw 'No target Flush reached the namespace' }
$file = Join-Path $volumePath 'verify.bin'
# Check the application-level barrier as well as explicit SYNCHRONIZE CACHE.
$stream = [IO.File]::Open((Join-Path $volumePath 'win32-flush.bin'), 'CreateNew', 'Write', 'None')
try {
    $payload = New-Object byte[] 65536
    $stream.Write($payload, 0, $payload.Length)
    $fileFlushBefore = Get-Trace 'SimFlushes'
    $stream.Flush($true)
    $fileFlushAfter = Get-Trace 'SimFlushes'
    if ($fileFlushAfter -le $fileFlushBefore) { throw 'FileStream.Flush(true) did not reach the target' }
} finally { $stream.Dispose() }
$hash = (Get-FileHash -LiteralPath $file).Hash
$reopens = Get-Trace 'TraceControllerReopens'
$losses = Get-Trace 'SimLinkLosses'
try {
    New-ItemProperty $registry -Name LinkDown -Value 1 -PropertyType DWord -Force | Out-Null
    Start-Sleep -Milliseconds 300
    $failed = Invoke-FioJob 'disconnected-read' @('--readonly','--allow_file_create=0','--rw=read','--size=4k')
    if ($failed.Code -eq 0 -or !$failed.Job.error -or $failed.Job.read.io_bytes -ne 0) { throw 'Expected an unsuccessful, zero-byte direct read' }
    $failedWrite = Invoke-FioJob 'disconnected-write' @('--allow_file_create=0','--rw=write','--overwrite=1','--size=4k')
    if ($failedWrite.Code -eq 0 -or !$failedWrite.Job.error -or $failedWrite.Job.write.io_bytes -ne 0) { throw 'Expected an unsuccessful, zero-byte direct write' }
    $flushesOffline = Get-Trace 'SimFlushes'
    $failedSync = [NvmeofScsi]::Send([int]$disk.Number, $sync)
    if ($failedSync -ne 'ScsiStatus=0x02' -or (Get-Trace 'SimFlushes') -ne $flushesOffline) { throw "Expected CHECK CONDITION for disconnected Flush, got $failedSync" }
    if ((Get-Trace 'SimLinkLosses') -le $losses) { throw 'Expected a recorded link loss' }
} finally {
    New-ItemProperty $registry -Name LinkDown -Value 0 -PropertyType DWord -Force | Out-Null
}
for ($i=0; $i -lt 40 -and (Get-Trace 'TraceControllerReopens') -le $reopens; $i++) { Start-Sleep -Milliseconds 250 }
if ((Get-Trace 'TraceControllerReopens') -le $reopens -or (Get-Trace 'TraceControllerReopenStatus') -ne 0) { throw 'Controller did not reconnect' }
$read = Invoke-FioJob 'verify-reconnected' ($verify + '--verify_only=1')
if ($read.Code -ne 0 -or $read.Job.error -or $read.Job.read.total_ios -ne 3072) { throw 'Post-reconnect verification failed' }
$final = (Get-FileHash -LiteralPath $file).Hash
if ($hash -ne $final -or (Get-Volume -DriveLetter $letter).UniqueId -ne $volume.UniqueId) { throw 'Volume or contents changed' }
[pscustomobject]@{
    Service='nvmeofrdsim'; DriverSHA256=(Get-FileHash "$env:SystemRoot\System32\drivers\nvmeofrdsim.sys").Hash
    Model=$disk.FriendlyName; Serial=$disk.SerialNumber; Bus=$disk.BusType.ToString(); Bytes=$disk.Size
    SectorBytes=$disk.LogicalSectorSize; Volume=$volume.UniqueId; FileSystem=$volume.FileSystem; Drive=$letter
    FileFlushBefore=$fileFlushBefore; FileFlushAfter=$fileFlushAfter
    FlushesBefore=$before; FlushesAfter=$after; LinkLosses=(Get-Trace 'SimLinkLosses')-$losses
    DisconnectedFioError=$failed.Job.error; DisconnectedReadBytes=$failed.Job.read.io_bytes
    DisconnectedWriteError=$failedWrite.Job.error; DisconnectedWriteBytes=$failedWrite.Job.write.io_bytes
    DisconnectedFlush=$failedSync; OnlineFlush=$syncStatus
    Reopens=(Get-Trace 'TraceControllerReopens')-$reopens; VerifiedBlocks=$read.Job.read.total_ios
    SHA256Before=$hash; SHA256After=$final
} | ConvertTo-Json | Tee-Object -FilePath (Join-Path $out 'result.json')
