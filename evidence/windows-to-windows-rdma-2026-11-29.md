# Windows-to-Windows NVMe/RDMA disk mapping

Windows Server 2025 (build 26100) used the project's StorPort initiator code to mount a file-backed namespace served by F5 on a second Windows machine. The target hosted the backing file on NTFS. A software NDK provider in the guest and simulated NetworkDirect queues on the target exchanged capsules, completions and data over an SSH-forwarded byte stream. Both Windows storage stacks and the F5 command handlers ran on the two machines. Native StorPort subsequently mapped an 80 MiB disk through the cabled ports of one ConnectX-3 Pro, mounted NTFS, and reopened the same namespace after F5 restarted. The NTFS file digest matched across the restart. Hardware throughput and physical-link recovery remain unmeasured. The F5 user-mode hardware run appears below. [Native driver hardware results](native-rdma-connectx3-2026-11-29.md)

## Results

| Check | Observation |
|---|---|
| Discover a Windows export | The guest opened the admin and I/O queues, identified NSID 1, and enumerated 50,331,648 bytes with 512-byte sectors. It created GPT, formatted NTFS, wrote a file and read it back. |
| Force Unit Access (FUA) | A Windows SCSI WRITE(10) with FUA completed for 128 KiB at LBA 2048. Before sending an explicit Flush, an independent read on the target returned SHA-256 `d87f6f913530acaaf282016fe580702efaea7b7f7c8f5273b4dccf38ccaf7d89`. Flush and guest readback then succeeded. |
| Large namespace | A sparse file of 2,199,056,809,984 bytes exported 4,295,032,832 sectors. WRITE(16) with FUA and READ(16) transferred 131,072 bytes at LBA `0x100000800`. The target independently checked those bytes and both zero-valued adjacent sectors. |
| Filesystem above 2 TiB | The guest formatted a 24 MiB NTFS partition at byte offset 2,199,027,449,856 and wrote `S:\peer.bin`. After the guest took the disk offline, the target parsed the GPT and extracted the file from the backing image using 7-Zip's NTFS reader. Both the file and the high-LBA transfer matched SHA-256 `ede3e1c62cbfd27bbe47ad56e85c6b50e554ecb2bb6d6e1d3fca30ce8ed2289b`. |
| Disconnect and recover | After stopping F5, a different file of identical size was presented. The host returned `0xC0000012` (STATUS_WRONG_VOLUME). Restoring the original file let the host reopen automatically with the same disk UniqueId. Bringing it online restored its NTFS drive letter and file checksum. Tested at both 48 MiB and 2 TiB + 32 MiB. |
| Target regressions | On 2 MiB and 64 MiB scratch images, the loopback suite verified FUA, Flush, bounded DSM deallocation, Write Zeroes, adjacent sectors, out-of-range requests and exclusion of a competing file writer. The in-process connection suite and both C/C++ NDK self-tests also passed. With the peer disabled, the original RAM fixture passed NTFS, FUA and malformed-completion recovery. |

[Recorded guest and target output](windows-to-windows-rdma-2026-11-29.txt)

The target returns a namespace UUID derived from the backing file's Windows volume serial number, file ID and creation time. A copy is a different namespace. Filesystems without the required file identity information cannot supply this UUID for automatic reconnect. Images larger than 48 MiB must contain whole 512-byte sectors. They use file I/O with 128 KiB registered transfer buffers per outstanding slot. The current native initiator splits larger storage requests into at most 64 KiB commands.

## Physical Windows NetworkDirect loopback

On a Windows 11 Pro for Workstations host (build 26200), the HP 544+FLR-QSFP / ConnectX-3 Pro ports were cabled together. Both links reported 40 Gb/s with WinOF 5.50.14740.1 and RDMA operational. Using the same F5 binary as the two-host fixture, the target bound to 192.168.100.2 and the user-mode initiator to 192.168.100.3. Four I/O queues connected and the protocol suite completed 75 I/O commands with zero reported failures on either endpoint.

The initiator then wrote a 64 MiB source file to a new file-backed namespace in 1,024 commands, issued Flush, and opened another connection to read the entire image back. The source, backing image and returned file had identical SHA-256 digests. While idle both ports recorded zero RDMA byte deltas. During the write, port #6 transmitted 70,301,956 RDMA bytes and port #5 received 68,272,396. During the read, port #5 transmitted 70,276,260 and port #6 received 68,246,400. These are adapter counters. The 40 Gb/s value is the negotiated link speed. This run exercised F5 at both ends of a single physical adapter. [Hardware output and file digests](connectx3-windows-loopback-2026-11-29.txt)

## Connecting two Windows hosts with physical RDMA adapters

Use an isolated RDMA link with compatible providers. The target needs a NetworkDirect v2 user-mode provider for its IPv4 interface. The initiator needs an NDKPI provider, a test-signing Windows installation that trusts the package's public test certificate, and the WDK DevCon tool. The addresses below are examples. The native initiator currently supports one namespace per adapter.

On the target, start F5 using the target adapter address and the path to a disposable raw disk image. An absent or empty file becomes a 48 MiB image. A pre-sized raw file exports its existing capacity. F5 holds the file for exclusive writing while it serves it.

```powershell
.\f5_interop.exe -target 192.0.2.10 4420 -serve 0 -reconnectwait 300 -nsfile D:\scratch\windows-ns.img
```

On the initiator, run elevated from the native initiator package directory. Generate a host UUID once and retain it for subsequent starts. Use the IP assigned to the local RDMA adapter. On an existing installation restart its adapter after changing configuration.

```powershell
Get-NetAdapterRdma
$hostId = [guid]::NewGuid()
.\set_nvmetcp_target.ps1 -RdmaLocalAddress 192.0.2.11 -Address 192.0.2.10 -Port 4420 -SubsystemNqn 'nqn.2024-01.local.rdma:windows-nd' -NamespaceId 1 -HostId $hostId
devcon.exe install .\nvmeofrdma.inf 'root\nvmeofrdma'
Get-Disk | Select-Object Number,FriendlyName,SerialNumber,UniqueId,Size,LogicalSectorSize
Get-ItemProperty 'HKLM:\SYSTEM\CurrentControlSet\Services\nvmeofrdma\Parameters' | Select-Object TraceNdk*,TraceIdentify*,TraceEngineAttach
```

Match the disk identity and size to the exported test image before bringing it online. Use one writable host per ordinary NTFS volume. For hardware acceptance repeat the file checksum, Flush/FUA and disconnect/reconnect checks above. This release exports a regular file on Windows. Direct export of a Windows physical disk is outside the verified configuration.

## Reproducing the software tests

With MSVC and the extracted Microsoft NetworkDirect 2.0.1 SDK installed, run these commands from the repository root. The Python test creates fresh temporary images.

```powershell
.\src\run_f5.ps1 -BuildOnly -NetworkDirectSdk C:\sdk\NetworkDirect
.\src\f5_interop.exe -simconnect
python tests/ndk/test_windows_peer.py src/f5_interop.exe
.\src\run_wire.ps1 -Suite ndk
```

For a two-machine test without RDMA hardware, run `f5_interop.exe -simpeer 28497 D:\scratch\windows-ns.img` on the target. On a separate Windows test initiator, forward local loopback port 28497 to the target's loopback port. For example, with SSH access to the target, keep `ssh -NT -o ExitOnForwardFailure=yes -L 127.0.0.1:28497:127.0.0.1:28497 user@target` running on the initiator.

In the disposable guest use the separate `nvmeofndkqa` fixture package and its trusted test certificate. Configure `HKLM:\SYSTEM\CurrentControlSet\Services\nvmeofndkqa\Parameters` before installing `root\nvmeofndkqa`. Use DWORD values `TestPeerLoopbackPort=28497`, `InterfaceIndex=1`, `NamespaceId=1`, `TargetPort=4420`, string values `LocalIPv4=127.0.0.1`, `TargetIPv4=127.0.0.1`, `TargetNqn=nqn.2024-01.local.rdma:windows-nd`, and a unique host NQN and corresponding 16-byte binary HostId in UUID display order. The fixture uses the software peer only when the loopback port is set. All socket endpoints in this setup listen on loopback. The fixture carries only its documented subset of capsule and data exchanges. This stream is a project test transport.

[Native driver build and fixture packaging](native-rdma-storport-2026-11-29.md) 路 [File-target regression](../tests/ndk/test_windows_peer.py)
