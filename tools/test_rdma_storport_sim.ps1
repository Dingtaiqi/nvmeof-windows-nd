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
Initialize-Disk -Number $disk.Number -PartitionStyle MBR
$part = New-Partition -DiskNumber $disk.Number -UseMaximumSize -DriveLetter $letter
$volume = $part | Format-Volume -FileSystem NTFS -AllocationUnitSize 4096 -NewFileSystemLabel 'RDSIMTEST' -Confirm:$false
if ((Get-Partition -DriveLetter $letter).DiskNumber -ne $disk.Number -or $volume.FileSystemLabel -ne 'RDSIMTEST') { throw 'Volume mismatch' }

function Get-Trace([string]$Name) {
    return [uint32]((Get-ItemProperty -LiteralPath $registry).$Name)
}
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
    FlushesBefore=$before; FlushesAfter=$after; LinkLosses=(Get-Trace 'SimLinkLosses')-$losses
    DisconnectedFioError=$failed.Job.error; DisconnectedReadBytes=$failed.Job.read.io_bytes
    DisconnectedWriteError=$failedWrite.Job.error; DisconnectedWriteBytes=$failedWrite.Job.write.io_bytes
    DisconnectedFlush=$failedSync; OnlineFlush=$syncStatus
    Reopens=(Get-Trace 'TraceControllerReopens')-$reopens; VerifiedBlocks=$read.Job.read.total_ios
    SHA256Before=$hash; SHA256After=$final
} | ConvertTo-Json | Tee-Object -FilePath (Join-Path $out 'result.json')
