# SPDX-FileCopyrightText: 2026 Dingtaiqi
# SPDX-License-Identifier: Apache-2.0
# Configure the standard NVMe/TCP or native NVMe/RDMA miniport before starting the adapter.

param(
    [Parameter(Mandatory)][IPAddress] $Address,
    [ValidateRange(1, 65535)][int] $Port = 4420,
    [Parameter(Mandatory)][ValidatePattern('^[!-~]{1,223}$')][string] $SubsystemNqn,
    [Parameter(Mandatory)][Guid] $HostId,
    [ValidatePattern('^[!-~]{1,223}$')][string] $HostNqn,
    [IPAddress] $RdmaLocalAddress,
    [ValidateRange(1,4294967294)][uint32] $NamespaceId = 1
)

$ErrorActionPreference = 'Stop'
if ($Address.AddressFamily -ne [Net.Sockets.AddressFamily]::InterNetwork -or
    $Address.Equals([IPAddress]::Any) -or $HostId -eq [Guid]::Empty) {
    throw 'Enter a nonzero IPv4 address and a nonzero host UUID.'
}
if (-not $RdmaLocalAddress -and $NamespaceId -ne 1) { throw 'Namespace selection requires the RDMA transport.' }
if (-not $HostNqn) {
    $HostNqn = "nqn.2014-08.org.nvmexpress:uuid:$($HostId.ToString('D'))"
}

# NVMe carries UUID bytes in display order. Guid.ToByteArray uses mixed endian.
$hex = $HostId.ToString('N')
$wireId = [byte[]]::new(16)
for ($i = 0; $i -lt $wireId.Length; $i++) {
    $wireId[$i] = [Convert]::ToByte($hex.Substring(2 * $i, 2), 16)
}

$key = 'HKLM:\Software\NVMeoFProbe'
if ($RdmaLocalAddress) {
    if ($RdmaLocalAddress.AddressFamily -ne [Net.Sockets.AddressFamily]::InterNetwork) {
        throw 'Enter the IPv4 address of the local RDMA interface.'
    }
    $interface = @(Get-NetIPAddress -AddressFamily IPv4 -IPAddress $RdmaLocalAddress.ToString() -ErrorAction Stop)
    if ($interface.Count -ne 1) { throw 'The RDMA source must identify exactly one local interface.' }
    $key = 'HKLM:\SYSTEM\CurrentControlSet\Services\nvmeofrdma\Parameters'
}
if (-not (Test-Path -LiteralPath $key)) {
    [void](New-Item -Path $key -Force)
}
if ($RdmaLocalAddress) {
    [void](New-ItemProperty -Path $key -Name NamespaceId -PropertyType DWord -Value ([BitConverter]::ToInt32([BitConverter]::GetBytes($NamespaceId),0)) -Force)
    [void](New-ItemProperty -Path $key -Name LocalIPv4 -PropertyType String -Value $RdmaLocalAddress.ToString() -Force)
    [void](New-ItemProperty -Path $key -Name InterfaceIndex -PropertyType DWord -Value $interface[0].InterfaceIndex -Force)
}
[void](New-ItemProperty -Path $key -Name TargetNqn -PropertyType String -Value $SubsystemNqn -Force)
[void](New-ItemProperty -Path $key -Name TargetPort -PropertyType DWord -Value $Port -Force)
[void](New-ItemProperty -Path $key -Name HostNqn -PropertyType String -Value $HostNqn -Force)
[void](New-ItemProperty -Path $key -Name HostId -PropertyType Binary -Value $wireId -Force)
[void](New-ItemProperty -Path $key -Name TargetIPv4 -PropertyType String -Value $Address.ToString() -Force)
Write-Host "Configured ${Address}:${Port} for NQN $SubsystemNqn"
