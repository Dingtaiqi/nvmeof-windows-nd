# Native NVMe/RDMA StorPort initiator

Tested on 2026-11-29 with Windows Server 2025 build 26100, x64 WDK 10.0.26100.0 and Ubuntu kernel 7.0.0-43-generic.

## What runs where

| Test | Execution path | Observed result |
|---|---|---|
| Native driver on Windows | StorPort → `nvmeofrdma.sys` → WSK/NDKPI, on a VM with zero RNICs | The test-signed package installed, started and survived three disable/enable cycles. Opening the NDK adapter returned `0xC0010011`. Only the system disk was present. The adapter unloaded. |
| Windows disk and error recovery | StorPort → same native RDMA client → a separate in-kernel NDK test provider backed by RAM | Invalid NSID 8 exposed no disk. Selecting NSID 7 exposed one 48 MiB disk with 512-byte sectors. A 128 KiB FUA write, SCSI Flush and readback matched. A wrong completion CID produced CHECK CONDITION. Both queues reopened and the data matched again. GPT, NTFS and a file flushed to disk passed. |
| Linux target interoperability | Shared production host capsule/bring-up code → Linux verbs → Soft-RoCE → stock `nvmet-rdma` in another VM | Five independent controller connections passed Identify Controller, Namespace and Namespace Descriptors, keyed 64 KiB FUA write, Flush, Read and Keep Alive on a 4 KiB-sector namespace. Target-side bytes matched and all bytes outside the tested region remained zero. A fresh stock Linux host connection independently read the same digest. |
| Physical Windows loopback | Native StorPort → ConnectX-3 Pro, cabled port to port → Windows F5 file target | One 80 MiB disk enumerated. A marker read, 128 KiB FUA write, independent target check, Flush and readback passed. A subsequent run mounted GPT/NTFS and verified the same disk and file after restarting F5. [Hardware details and test boundary](native-rdma-connectx3-2026-11-29.md) |
| Physical Windows-to-Linux | Windows StorPort → vendor NDK provider → physical RNIC → Linux RDMA target | Outstanding. The Windows VM has VirtIO networking. The ConnectX-3 Pro used its two ports for the Windows loopback above. A Windows physical-to-Linux RDMA link and disk I/O on that link have yet to be demonstrated. |

Windows Driver Verifier ran with special pool, force IRQL checking and pool tracking (`0xB`). The native driver and the provider fixture loaded and unloaded. The guest reported zero bugcheck events during this verifier boot. The fixture supplies WSK's NDK dispatch table at build time. Its MRs validate address bounds, access direction and keys, its CQ returns the receive before the send, and it exercises pending completions. The fixture uses a distinct service, INF, disk identity and binary. The hardware driver loads the WSK provider's dispatch table. [Windows transcript](native-rdma-windows-verifier.txt) · [Linux transcript](native-rdma-linux-interop.txt) · [Microsoft NDKPI object lifetime](https://learn.microsoft.com/en-us/windows-hardware/drivers/network/ndkpi-object-lifetime-requirements)

## Implementation and limits

The initiator creates an admin queue, requests one I/O queue, enables the controller, and identifies the selected namespace. The first implementation executes one command at a time. It registers separate local capsule, remotely readable write and remotely writable read buffers. Payloads above 64 KiB are split and the controller's MDTS can reduce the limit further. The StorPort path supports 512-byte and 4 KiB logical blocks, 64-bit LBAs, FUA and Flush. On reconnect it checks geometry and namespace identity before issuing further application I/O. An interrupted write completes with an error and the driver leaves retry decisions to the caller.

One configured namespace per adapter is supported. The test package targets IPv4, the NVM command set and unprotected sector data. Authentication negotiation, multi-queue parallelism and multipath remain open. Cross-host physical interoperability, endurance and performance relative to Linux remain unmeasured. Provider calls that stall inside a vendor driver can exceed the client's completion deadline. The older two-port ConnectX-3 Pro probe recorded a stall in its first SEND. [Probe trace](NDK-LOOPBACK-2026-10-18.md)

## Build and test on an RNIC

Build from a Visual Studio/WDK machine with the kit paths described in the repository README.

```powershell
.\src\driver\build_d2.cmd --rdma-native --optimized --unsigned
.\tools\package_nvmetcp_test.ps1 -Transport rdma -DriverBinary .\src\driver\sym\rdma\nvmeofrdma.sys -OutputDirectory .\rdma-test-package -CertificateThumbprint $thumbprint
```

Use a test-signing Windows installation that trusts the selected test certificate. The physical Linux endpoint needs a reachable RDMA port, a disposable exported namespace, and a matching allowed host NQN. Set the following values to the two endpoints' real addresses and the exported subsystem. The local address selects the Windows interface index. Keep the host UUID stable for reconnection.

```powershell
Get-NetAdapterRdma
.\set_nvmetcp_target.ps1 -RdmaLocalAddress 192.0.2.11 -Address 192.0.2.10 -Port 4420 -SubsystemNqn 'nqn.2026-11.example:scratch' -NamespaceId 1 -HostId '87d3bd6b-b6b2-46be-b647-1ff27caad4cb'
devcon.exe install .\nvmeofrdma.inf 'root\nvmeofrdma'
Get-ItemProperty 'HKLM:\SYSTEM\CurrentControlSet\Services\nvmeofrdma\Parameters' | Select-Object TraceNdk*,TraceIdentify*,TraceEngineAttach
Get-Disk | Select-Object Number,FriendlyName,SerialNumber,UniqueId,Size,LogicalSectorSize
```

The local test archive includes the configuration script. When packaging from source, run the script from `tools`. Initial discovery retries while the target is absent. After a disk attaches, changing targets requires restarting the adapter. For first hardware acceptance, prefill a known sector on the scratch export and compare the Windows read against the Linux digest. Follow with a write, Flush, independent Linux verification and a disconnect/reconnect before measuring throughput. For removal, take the test disk offline and remove the specific root adapter instance with DevCon.

## Reproduce the software checks

- Build the provider fixture with `src\driver\build_d2.cmd --ndk-provider-test --optimized --unsigned` and package its `sym\ndkqa\nvmeofndkqa.sys` with `-Transport ndkqa`. In a disposable Windows VM, put the native connection parameters under `Services\nvmeofndkqa\Parameters`, set `TargetNqn=nqn.2026-11.test:ndk-fixture` and `NamespaceId=7`. Install `root\nvmeofndkqa`. The fixture verification script accepts only its fresh 48 MiB RAW disk and creates a GPT partition and NTFS volume. [Fixture test](../tests/ndk/verify.ps1)
- Run `src\run_wire.ps1 -Suite ndk` for the portable C and C++ tests. They cover controller-ready timeout, fatal status, queue limits, authentication-required rejection, malformed completions, CQ ordering and encoding an LBA above 32 bits.
- On two Linux hosts with compatible RDMA links, use a **disposable** 16 MiB, 4 KiB-LBA export on port 4497. The dedicated regression client expects subsystem `nqn.2026-11.test:native-ndk-9197`, host `nqn.2026-11.test:ndk-host-9197` and NSID 1. Build with `gcc -std=gnu11 -O2 -Wall -Wextra -Werror linux/rdma_host_interop.c -lrdmacm -libverbs -o interop`. Running `./interop TARGET_IPV4 --write-scratch` writes 64 KiB at byte offset 65536. [Interop test](../linux/rdma_host_interop.c)

## Local 0.1.0.2 test package

For the 0.1.0.3 package used on the physical Windows adapter, see the [ConnectX-3 Pro results](native-rdma-connectx3-2026-11-29.md).

Version `0.1.0.2`. The native x64 zip contains its SYS, INF, signed catalog, public test certificate and PowerShell configuration helper. Its catalog and embedded signature were checked in the isolated test environment. Local builds signed with a different certificate will have different hashes.

| Artifact | SHA-256 |
|---|---|
| Native test zip | `8fd60041c770c5d8bec1caae69c2208a8c38bc0396a18e18030726ec85b0e7aa` |
| Native signed SYS | `f784fdccf2833bb7a8eeee185136f0fdb934f9b9dc69002c76bcb33064f72dc6` |
| Provider-fixture signed SYS | `2c40ce821ccc46e8efd85ce4b7f174a0ca229f22b14e2d67693af9e07e11393f` |
