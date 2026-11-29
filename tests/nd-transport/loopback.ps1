# SPDX-License-Identifier: Apache-2.0
# Run the two benchmark processes on a Windows workstation with two cabled RDMA ports.
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$Program,
    [Parameter(Mandatory)][string]$ServerAddress,
    [Parameter(Mandatory)][string]$ClientAddress,
    [Parameter(Mandatory)][ValidateRange(1,65535)][int]$Port,
    [ValidateSet('latency','throughput')][string]$Mode = 'latency',
    [ValidateRange(64,1048576)][int]$Size = 4096,
    [ValidateRange(1,64)][int]$Depth = 1,
    [ValidateRange(1,1000000)][int]$Iterations = 1000,
    [ValidateRange(0,1000000)][int]$Warmup = 100,
    [ValidateRange(2,3600)][int]$TimeoutSeconds = 60,
    [Parameter(Mandatory)][string]$OutputDirectory
)
$ErrorActionPreference = 'Stop'
$programPath = (Get-Item -LiteralPath $Program -ErrorAction Stop).FullName
if (Test-Path -LiteralPath $OutputDirectory) { throw "Choose a new output directory: $OutputDirectory" }
if ($Mode -eq 'latency' -and $Depth -ne 1) { throw 'Full RTT uses depth 1.' }
$interfaces = foreach ($address in $ServerAddress, $ClientAddress) {
    $ip = Get-NetIPAddress -AddressFamily IPv4 -IPAddress $address
    $nic = Get-NetAdapter -InterfaceIndex $ip.InterfaceIndex
    if ($nic.Status -ne 'Up') { throw "Interface down: $address" }
    $nic
}
if ($interfaces[0].ifIndex -eq $interfaces[1].ifIndex) { throw 'Choose two distinct physical ports.' }
function Get-PortCounters {
    $rows = @(Get-CimInstance Win32_PerfRawData_Counters_RDMAActivity)
    foreach ($nic in $interfaces) {
        # Windows performance counters substitute a hyphen for a slash.
        $name = $nic.InterfaceDescription.Replace('/','-')
        $row = @($rows | Where-Object Name -eq $name)
        if ($row.Count -ne 1) { throw "Could not uniquely identify RDMA counters for $name" }
        [pscustomobject]@{name=$name; rx=[uint64]$row[0].RDMAInboundBytesPersec; tx=[uint64]$row[0].RDMAOutboundBytesPersec}
    }
}
$dir = (New-Item -Path $OutputDirectory -ItemType Directory).FullName
$common = @('--port', $Port, '--mode', $Mode, '--size', $Size, '--depth', $Depth,
            '--iterations', $Iterations, '--warmup', $Warmup, '--json')
$before = @(Get-PortCounters)
$server = $null
$client = $null
try {
    $server = Start-Process -FilePath $programPath -ArgumentList (@('server','--local',$ServerAddress)+$common) -WindowStyle Hidden -PassThru -RedirectStandardOutput "$dir/server.json" -RedirectStandardError "$dir/server.err"
    $null = $server.Handle
    $startup = [Diagnostics.Stopwatch]::StartNew()
    do {
        $ready = (Test-Path "$dir/server.err") -and ((Get-Content "$dir/server.err" -Raw) -match '(?m)^listening on ')
        if ($ready) {break}
        if ($server.HasExited -or $startup.Elapsed.TotalSeconds -ge 12) {throw "Listener failed to start. See $dir/server.err"}
        Start-Sleep -Milliseconds 50
    } while ($true)
    $client = Start-Process -FilePath $programPath -ArgumentList (@('client','--local',$ClientAddress,'--peer',$ServerAddress)+$common) -WindowStyle Hidden -PassThru -RedirectStandardOutput "$dir/client.json" -RedirectStandardError "$dir/client.err"
    $null = $client.Handle
    if (!$client.WaitForExit($TimeoutSeconds*1000) -or !$server.WaitForExit(15000)) {throw "Benchmark timed out. See $dir"}
    if ($client.ExitCode -ne 0 -or $server.ExitCode -ne 0) {throw "Process failure ($($client.ExitCode), $($server.ExitCode)). See $dir"}
    $result = Get-Content "$dir/client.json" -Raw | ConvertFrom-Json
    $peer = Get-Content "$dir/server.json" -Raw | ConvertFrom-Json
    if ($result.role -ne 'client' -or $peer.role -ne 'server' -or $result.local_address -ne $ClientAddress -or
        $result.peer_address -ne $ServerAddress -or $peer.local_address -ne $ServerAddress -or $result.elapsed_ns -le 0) {
        throw "Unexpected endpoint addresses, roles or clock. See $dir"
    }
    foreach ($measurement in $result, $peer) {
        if ($measurement.verified -ne $Iterations -or $measurement.warmup -ne $Warmup -or $measurement.mode -ne $Mode -or
            $measurement.depth -ne $Depth -or $measurement.message_bytes -ne $Size -or $measurement.port -ne $Port) {
            throw "Incomplete or mismatched measurement. See $dir"
        }
    }
    $measuredBytes = [long]$Size * $Iterations
    if ($Mode -eq 'throughput' -and $result.payload_bytes -ne $measuredBytes) {throw 'Unexpected measured byte count.'}
    $after = @(Get-PortCounters)
    $deltas = for ($i=0; $i -lt 2; $i++) {
        $rx = $after[$i].rx - $before[$i].rx
        $tx = $after[$i].tx - $before[$i].tx
        if ($rx -le 0 -or $tx -le 0) {throw "No bidirectional RDMA traffic on $($after[$i].name)"}
        [pscustomobject]@{interface=$after[$i].name; rx_bytes=$rx; tx_bytes=$tx}
    }
    if ($deltas[0].rx_bytes -lt $measuredBytes -or $deltas[1].tx_bytes -lt $measuredBytes) {
        throw 'The forward RDMA port counters do not cover the measured DATA bytes.'
    }
    if ($Mode -eq 'latency' -and ($deltas[0].tx_bytes -lt $measuredBytes -or $deltas[1].rx_bytes -lt $measuredBytes)) {
        throw 'The return RDMA port counters do not cover the measured reply bytes.'
    }
    [pscustomobject]@{client=$result; server=$peer; ports=$deltas; executable_sha256=(Get-FileHash -LiteralPath $programPath).Hash} |
        ConvertTo-Json -Depth 6 | Set-Content -LiteralPath "$dir/result.json" -Encoding UTF8
    Write-Output "Verified $Iterations measured messages on two RDMA ports. Results in $dir"
} finally {
    foreach ($p in $client, $server) {
        if ($p) {if (!$p.HasExited) {$p.Kill(); $p.WaitForExit()}; $p.Dispose()}
    }
}
