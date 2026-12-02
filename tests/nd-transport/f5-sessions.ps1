# SPDX-License-Identifier: Apache-2.0
# Exercise successive controllers on one physical F5 listener and a RAM namespace.
param(
    [Parameter(Mandatory)][string]$Target,
    [Parameter(Mandatory)][string]$Initiator,
    [Parameter(Mandatory)][ipaddress]$ServerAddress,
    [Parameter(Mandatory)][ipaddress]$ClientAddress,
    [Parameter(Mandatory)][ValidateRange(1,65535)][int]$Port,
    [Parameter(Mandatory)][string]$OutputDirectory,
    [ValidateRange(1,10000)][int]$Sessions = 32,
    [switch]$DelayedFirstConnect
)
$ErrorActionPreference = 'Stop'
$serverExe = (Get-Item -LiteralPath $Target).FullName
$clientExe = (Get-Item -LiteralPath $Initiator).FullName
$ports = foreach ($address in $ServerAddress, $ClientAddress) {
    $ip = Get-NetIPAddress -IPAddress $address.IPAddressToString -AddressFamily IPv4
    $nic = Get-NetAdapter -InterfaceIndex $ip.InterfaceIndex
    if ($nic.Status -ne 'Up' -or !(Get-NetAdapterRdma -Name $nic.Name).OperationalState) {
        throw "RDMA port unavailable at $address"
    }
    $nic.ifIndex
}
if ($ports[0] -eq $ports[1]) { throw 'Choose two separate RDMA ports.' }
$dir = (New-Item -Path $OutputDirectory -ItemType Directory).FullName
$serverLog = Join-Path $dir 'target.log'
$server = $null
$client = $null
$reader = $null
$pattern = @(0,1,4,8)
try {
    # A new initiator opens an adapter and registers memory before requesting
    # its connection. Allow time for this on a busy host between controllers.
    $idleSeconds = 30
    $targetArgs = "-target $ServerAddress $Port -serve 0"
    if (!$DelayedFirstConnect) { $targetArgs += " -reconnectwait $idleSeconds" }
    $server = Start-Process $serverExe -ArgumentList $targetArgs -PassThru -WindowStyle Hidden -RedirectStandardOutput $serverLog -RedirectStandardError "$dir/target.err"
    $null = $server.Handle
    $stream = [IO.File]::Open($serverLog, 'Open', 'Read', 'ReadWrite')
    $reader = [IO.StreamReader]::new($stream)
    for ($n = 1; $n -le $Sessions; $n++) {
        $ready = [Diagnostics.Stopwatch]::StartNew()
        do {
            $line = $reader.ReadLine()
            if ($line -match '^\[listener armed\]') { break }
            if ($server.HasExited -or $ready.Elapsed.TotalSeconds -ge 30) { throw "Listener did not rearm before session $n. See $serverLog" }
            if ($null -eq $line) { Start-Sleep -Milliseconds 50 }
        } while ($true)
        if ($DelayedFirstConnect -and $n -eq 1) { Start-Sleep -Seconds 7 }
        $server.Refresh()
        $handles = $server.HandleCount
        $queues = $pattern[($n - 1) % $pattern.Count]
        $mode = if ($queues) { "-queues $queues" } else { '-discover' }
        $log = "$dir/client-$n.log"
        $client = Start-Process $clientExe -ArgumentList "-initiator $ServerAddress $Port $ClientAddress $mode" -PassThru -WindowStyle Hidden -RedirectStandardOutput $log -RedirectStandardError "$dir/client-$n.err"
        $null = $client.Handle
        if (!$client.WaitForExit(60000)) { throw "Client timeout in session $n. See $log" }
        $lines = [IO.File]::ReadAllLines($log)
        if ($client.ExitCode -ne 0 -or 'initiator failures: 0' -notin $lines) { throw "Client failure in session $n. See $log" }
        if ($queues -eq 0) {
            $expected = '\[PASS\] the discovery log names at least one connectable subsystem'
        } elseif ($queues -eq 1) {
            $expected = '32 of 32 answered, 0 bytes differ'
        } else {
            $expected = "parallel read across every queue.* $queues of $queues queues answered, 0 queues with wrong data"
        }
        if (!($lines -match $expected)) { throw "Missing workload result for session $n. See $log" }
        [pscustomobject]@{session=$n; requested_queues=$queues; listener_handles=$handles} |
            Export-Csv -LiteralPath "$dir/sessions.csv" -NoTypeInformation -Append
        $client.Dispose()
        $client = $null
    }
    if (!$server.WaitForExit(($idleSeconds + 30) * 1000)) { throw "Target failed to exit after idle timeout. See $serverLog" }
    $lines = [IO.File]::ReadAllLines($serverLog)
    $counts = @($lines -match '^controller \d+ summary:')
    if ($server.ExitCode -ne 0 -or 'target failures: 0' -notin $lines -or $counts.Count -ne $Sessions) { throw "Expected $Sessions controller summaries. See $serverLog" }
    for ($n = 1; $n -le $Sessions; $n++) {
        $queues = $pattern[($n - 1) % $pattern.Count]
        $discovery = [int]($queues -eq 0)
        if ($counts[$n-1] -notmatch "^controller $n summary: connects=1 discovery=$discovery .*ioQueuesConnected=$queues\b") { throw "Incorrect session $n summary. See $serverLog" }
    }
    $total = $lines -match '^target summary:'
    if ($total.Count -ne 1 -or $total[0] -notmatch "^target summary: controllers=$Sessions connects=$Sessions\b") {
        throw "Unexpected target total after idle timeout: $total"
    }
    Write-Output "PASS $Sessions sessions on one listener, including idle shutdown"
} finally {
    if ($reader) { $reader.Dispose() }
    foreach ($proc in $client, $server) {
        if ($proc) {
            if (!$proc.HasExited) { $proc.Kill(); $proc.WaitForExit() }
            $proc.Dispose()
        }
    }
}
