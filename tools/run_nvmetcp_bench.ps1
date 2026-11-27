# SPDX-FileCopyrightText: 2026 Dingtaiqi
# SPDX-License-Identifier: Apache-2.0
# Benchmark the unpartitioned scratch namespace created by nvmet_tcp_lab.sh.

param(
    [Parameter(Mandatory)][string] $DiskSpd,
    [Parameter(Mandatory)][string] $OutputDirectory,
    [ValidateRange(1, 3600)][int] $Seconds = 10,
    [ValidateSet('4k', '64k', '1m')][string[]] $BlockSizes = @('4k', '64k', '1m'),
    [ValidateRange(1, 64)][int[]] $QueueDepths = @(1, 8, 32),
    [ValidateSet('read', 'write')][string[]] $Operations = @('read', 'write')
)

$ErrorActionPreference = 'Stop'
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
$diskSpdExe = (Resolve-Path -LiteralPath $DiskSpd).Path
$output = (New-Item -ItemType Directory -Path $OutputDirectory).FullName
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
            $case = "diskspd-$pattern-$block-qd$depth"
            $xml = Join-Path $output "$case.xml"
            $err = Join-Path $output "$case.stderr"
            & $diskSpdExe "-d$Seconds" -W2 -C0 "-b$block" "-o$depth" -t1 "-w$writePct" -Su -L -Rxml "#$($disk.Number)" 1> $xml 2> $err
            if ($LASTEXITCODE -ne 0) {
                throw "DiskSpd failed for $case. See $err"
            }
            [void][xml](Get-Content -LiteralPath $xml -Raw)
        }
    }
}
