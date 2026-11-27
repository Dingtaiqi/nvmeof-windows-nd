# SPDX-FileCopyrightText: 2026 Dingtaiqi
# SPDX-License-Identifier: Apache-2.0
# Benchmark the unpartitioned scratch namespace created by nvmet_tcp_lab.sh.

param(
    [string] $DiskSpd,
    [Parameter(Mandatory)][string] $OutputDirectory,
    [ValidateRange(1, 3600)][int] $Seconds = 10,
    [ValidateSet('4k', '64k', '1m')][string[]] $BlockSizes = @('4k', '64k', '1m'),
    [ValidateRange(1, 64)][int[]] $QueueDepths = @(1, 8, 32),
    [ValidateSet('read', 'write')][string[]] $Operations = @('read', 'write'),
    [ValidateSet(1, 2, 4, 8)][int] $Jobs = 1,
    [string] $Fio,
    [ValidateSet('4k', '64k', '1m')][string] $VerifyBlockSize = '64k'
)

$ErrorActionPreference = 'Stop'
if (-not $DiskSpd -and -not $Fio) {
    throw 'Supply DiskSpd or fio to run the benchmark.'
}
if ($DiskSpd -and $Jobs -ne 1) {
    throw 'Use fio for workloads with more than one job.'
}
$target = Get-ItemProperty 'HKLM:\Software\NVMeoFProbe'
if ($target.TargetNqn -cne 'nqn.2026-11.dev.ree:nvmetcp-perf') {
    throw 'The driver is not configured for the benchmark namespace.'
}
$disks = @(Get-Disk | Where-Object {
    $_.FriendlyName -like 'NVMeoFND*TCP REMOTE LUN*' -and $_.Size -eq 512MB
})
if ($disks.Count -ne 1) {
    throw 'Expected exactly one NVMeoFND TCP REMOTE LUN with a capacity of 512 MiB.'
}
$disk = $disks[0]
if ($disk.IsBoot -or $disk.IsSystem -or $disk.IsReadOnly -or $disk.PartitionStyle -ne 'RAW') {
    throw 'Expected a writable, unpartitioned scratch disk.'
}
$diskSpdExe = if ($DiskSpd) { (Resolve-Path -LiteralPath $DiskSpd).Path }
$fioExe = if ($Fio) { (Resolve-Path -LiteralPath $Fio).Path }
$device = "\\.\PhysicalDrive$($disk.Number)"
$span = "$([int](512 / $Jobs))M"
$output = (New-Item -ItemType Directory -Path $OutputDirectory).FullName
[pscustomobject]@{
    ProcessPriorityClass = (Get-Process -Id $PID).PriorityClass.ToString()
    Benchmark = if ($diskSpdExe) { 'diskspd' } else { 'fio' }
    Jobs = $Jobs
    Seconds = $Seconds
} | ConvertTo-Json | Set-Content -LiteralPath (Join-Path $output 'run-settings.json') -Encoding UTF8
$disk | ConvertTo-Json -Depth 2 | Set-Content -LiteralPath (Join-Path $output 'disk.json') -Encoding UTF8
Get-ItemProperty 'HKLM:\Software\NVMeoFProbe' |
    Select-Object TargetIPv4, TargetPort, TargetNqn, nvmeofnd_chunkkb, nvmeofnd_queues, nvmeofnd_pipelinedepth |
    ConvertTo-Json | Set-Content -LiteralPath (Join-Path $output 'driver-settings.json') -Encoding UTF8
Get-FileHash -LiteralPath (Join-Path $env:SystemRoot 'System32\drivers\nvmeofnd2.sys') |
    ConvertTo-Json | Set-Content -LiteralPath (Join-Path $output 'driver-binary.json') -Encoding UTF8

foreach ($pattern in $Operations) {
    $writePct = if ($pattern -eq 'write') { 100 } else { 0 }
    foreach ($block in $BlockSizes) {
        foreach ($depth in $QueueDepths) {
            $case = "$pattern-$block-qd$depth"
            if ($diskSpdExe) {
                $xml = Join-Path $output "diskspd-$case.xml"
                $err = Join-Path $output "diskspd-$case.stderr"
                & $diskSpdExe "-d$Seconds" -W2 -C0 "-b$block" "-o$depth" -t1 "-w$writePct" -Su -L -Rxml "#$($disk.Number)" 1> $xml 2> $err
                if ($LASTEXITCODE -ne 0) { throw "DiskSpd failed for $case. See $err" }
                [void][xml](Get-Content -LiteralPath $xml -Raw)
            } else {
                $json = Join-Path $output "fio-$case.json"
                & $fioExe --name=nvmetcp "--filename=$device" --thread=1 --ioengine=windowsaio --direct=1 `
                    "--rw=$pattern" "--bs=$block" "--iodepth=$depth" "--numjobs=$Jobs" `
                    "--size=$span" "--offset_increment=$span" --group_reporting=1 `
                    "--runtime=$Seconds" --ramp_time=2 --time_based=1 --lat_percentiles=1 `
                    --output-format=json "--output=$json"
                if ($LASTEXITCODE -ne 0) { throw "fio failed for $case. See $json" }
                $job = (Get-Content -LiteralPath $json -Raw | ConvertFrom-Json).jobs[0]
                if ($job.error -ne 0) { throw "fio reported I/O error $($job.error) in $json" }
            }
        }
    }
}

if ($fioExe) {
    $result = Join-Path $output 'fio-verify.json'
    & $fioExe --name=nvmetcp-windows-verify "--filename=$device" --thread=1 --ioengine=windowsaio --direct=1 `
        --rw=write "--bs=$VerifyBlockSize" --iodepth=8 --size=32M --verify=crc32c --verify_fatal=1 `
        --do_verify=1 --output-format=json "--output=$result"
    if ($LASTEXITCODE -ne 0) { throw "fio verification failed. See $result" }
    $job = (Get-Content -LiteralPath $result -Raw | ConvertFrom-Json).jobs[0]
    if ($job.error -ne 0 -or $job.write.io_bytes -ne 32MB -or $job.read.io_bytes -ne 32MB) {
        throw 'fio did not verify all 32 MiB of scratch data.'
    }
}

Get-ItemProperty 'HKLM:\Software\NVMeoFProbe' |
    Select-Object TraceCfgPhysicalPages, TraceChunkBytes, TraceQueueDepthConfigured, TracePipelineDepth, TraceBatchPeak |
    ConvertTo-Json | Set-Content -LiteralPath (Join-Path $output 'driver-queue.json') -Encoding UTF8
