# SPDX-License-Identifier: Apache-2.0
# Exercise listener timeout, incompatible peers and process loss on two cabled ports.
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$Program,
    [Parameter(Mandatory)][string]$ServerAddress,
    [Parameter(Mandatory)][string]$ClientAddress,
    [Parameter(Mandatory)][ValidateRange(1,65535)][int]$Port,
    [Parameter(Mandatory)][string]$OutputDirectory
)
$ErrorActionPreference = 'Stop'
$exe = (Get-Item -LiteralPath $Program).FullName
if (Test-Path -LiteralPath $OutputDirectory) {throw "Choose a fresh directory: $OutputDirectory"}
$dir = (New-Item -ItemType Directory -Path $OutputDirectory).FullName
$owned = New-Object 'System.Collections.Generic.List[System.Diagnostics.Process]'
$failures = @()
$serverIndex = (Get-NetIPAddress -IPAddress $ServerAddress -AddressFamily IPv4).InterfaceIndex
$clientIndex = (Get-NetIPAddress -IPAddress $ClientAddress -AddressFamily IPv4).InterfaceIndex
if ($serverIndex -eq $clientIndex) {throw 'Choose different RDMA interfaces.'}
$counterName = (Get-NetAdapter -InterfaceIndex $serverIndex).InterfaceDescription.Replace('/','-')
function Get-ReceivedBytes {
    $counter = @(Get-CimInstance Win32_PerfRawData_Counters_RDMAActivity | Where-Object Name -eq $counterName)
    if ($counter.Count -ne 1) {throw "Expected one RDMA counter for $counterName"}
    [long]$counter[0].RDMAInboundBytesPersec
}
function Start-Peer($tag, $role, $count, $timeoutMs) {
    $local = if ($role -eq 'server') {$ServerAddress} else {$ClientAddress}
    $options = @($role,'--local',$local,'--port',$Port,'--mode','throughput','--size',65536,
                 '--depth',16,'--iterations',$count,'--warmup',3,'--timeout-ms',$timeoutMs,'--json')
    if ($role -eq 'client') {$options += @('--peer',$ServerAddress)}
    $p = Start-Process $exe -ArgumentList $options -WindowStyle Hidden -PassThru -RedirectStandardOutput "$dir/$tag.json" -RedirectStandardError "$dir/$tag.err"
    $owned.Add($p)
    $null = $p.Handle
    if ($role -eq 'server') {
        $startup = [Diagnostics.Stopwatch]::StartNew()
        while (!((Test-Path "$dir/$tag.err") -and ((Get-Content "$dir/$tag.err" -Raw) -match '(?m)^listening on '))) {
            if ($p.HasExited -or $startup.Elapsed.TotalSeconds -gt 12) {throw "Listener failed to start in $tag"}
            Start-Sleep -Milliseconds 50
        }
    }
    $p
}
function Get-Failure($tag, $p) {
    if (!$p.WaitForExit(20000)) {throw "Process did not exit after $tag"}
    if ($p.ExitCode -eq 0 -or (Get-Item "$dir/$tag.json").Length -ne 0) {throw "Expected a failed run without a measurement in $tag"}
    [pscustomobject]@{case=$tag; exit_code=$p.ExitCode; error=(Get-Content "$dir/$tag.err" -Tail 1)}
}

try {
    $server = Start-Peer 'no-peer' 'server' 9 750
    $failures += Get-Failure 'no-peer' $server

    $server = Start-Peer 'mismatch-server' 'server' 71 2000
    $client = Start-Peer 'mismatch-client' 'client' 72 2000
    $failures += Get-Failure 'mismatch-server' $server
    $failures += Get-Failure 'mismatch-client' $client

    $before = Get-ReceivedBytes
    $server = Start-Peer 'drop-server' 'server' 1000000 15000
    $client = Start-Peer 'drop-client' 'client' 1000000 15000
    $active = [Diagnostics.Stopwatch]::StartNew()
    do {
        $delta = (Get-ReceivedBytes) - $before
        if ($client.HasExited -or $server.HasExited -or $active.Elapsed.TotalSeconds -gt 12) {
            throw 'No active transfer observed before the interruption.'
        }
    } while ($delta -lt 8MB)
    $client.Kill()
    $client.WaitForExit()
    $failures += Get-Failure 'drop-server' $server

    & "$PSScriptRoot/loopback.ps1" -Program $exe -ServerAddress $ServerAddress -ClientAddress $ClientAddress -Port $Port -Mode throughput -Size 65536 -Depth 16 -Iterations 257 -Warmup 3 -OutputDirectory "$dir/reconnected"
    [pscustomobject]@{failures=$failures; received_before_interruption=$delta; reconnected_messages=257; executable_sha256=(Get-FileHash $exe).Hash} |
        ConvertTo-Json -Depth 4 | Set-Content "$dir/result.json" -Encoding UTF8
    Write-Output "Verified failure exits and reuse of port $Port. Results in $dir"
} finally {
    foreach ($p in $owned) {
        if (!$p.HasExited) {$p.Kill(); $p.WaitForExit()}
        $p.Dispose()
    }
}
