# SPDX-FileCopyrightText: 2026 Dingtaiqi
# SPDX-License-Identifier: Apache-2.0
# Configure the standard NVMe/TCP miniport before starting the adapter.

param(
    [Parameter(Mandatory)][IPAddress] $Address,
    [ValidateRange(1, 65535)][int] $Port = 4420,
    [Parameter(Mandatory)][ValidatePattern('^[!-~]{1,223}$')][string] $SubsystemNqn,
    [Parameter(Mandatory)][Guid] $HostId,
    [ValidatePattern('^[!-~]{1,223}$')][string] $HostNqn
)

$ErrorActionPreference = 'Stop'
if ($Address.AddressFamily -ne [Net.Sockets.AddressFamily]::InterNetwork -or
    $Address.Equals([IPAddress]::Any) -or $HostId -eq [Guid]::Empty) {
    throw 'Enter a nonzero IPv4 address and a nonzero host UUID.'
}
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
if (-not (Test-Path -LiteralPath $key)) {
    [void](New-Item -Path $key)
}
[void](New-ItemProperty -Path $key -Name TargetNqn -PropertyType String -Value $SubsystemNqn -Force)
[void](New-ItemProperty -Path $key -Name TargetPort -PropertyType DWord -Value $Port -Force)
[void](New-ItemProperty -Path $key -Name HostNqn -PropertyType String -Value $HostNqn -Force)
[void](New-ItemProperty -Path $key -Name HostId -PropertyType Binary -Value $wireId -Force)
[void](New-ItemProperty -Path $key -Name TargetIPv4 -PropertyType String -Value $Address.ToString() -Force)
Write-Host "Configured ${Address}:${Port} for NQN $SubsystemNqn"
