# NVMe over Fabrics for Windows (NVMe-oF)

[简体中文](README.zh-CN.md) · [Test results](TESTING.md) · [Development roadmap (中文)](ROADMAP.md)

Use a remote NVMe namespace as a disk on Windows. The project provides native x64 StorPort drivers for **NVMe/TCP** and **NVMe/RDMA**. Once connected, the disk appears in `Get-Disk` and Disk Management, where you can bring it online, mount existing partitions and assign a drive letter.

Windows can also serve storage. The included **F5** user-mode application uses Microsoft NetworkDirect to export a local file as an NVMe/RDMA namespace. F5 can also connect to a Linux `nvmet-rdma` target or present the remote storage through the Windows iSCSI initiator.

## Choose a connection

| What you want to do | Component and requirements |
| --- | --- |
| Mount a Linux NVMe/TCP export on Windows | Use the `nvmeofnd2.sys` StorPort initiator with a Linux `nvmet-tcp` target. An ordinary IPv4 connection is sufficient. |
| Map a namespace with the native Windows RDMA driver | Use the `nvmeofrdma.sys` StorPort initiator with an RDMA NIC and a kernel Network Direct provider (NDKPI). It opens one configured namespace per adapter. Physical Windows-to-Linux validation is still open. |
| Export a file from Windows over RDMA | Run F5 as a target. The backing file supplies the namespace, and the NIC needs a user-mode NetworkDirect v2 provider. [Windows file target setup](evidence/windows-to-windows-rdma-2026-11-29.md#connecting-two-windows-hosts-with-physical-rdma-adapters) |
| Access a Linux RDMA export through the built-in Windows iSCSI initiator | Run the F5 iSCSI bridge on Windows. It translates local iSCSI requests into NVMe/RDMA and defaults to read-only. [Linux interoperability guide](INTEROP_F5.en.md) · [Bridge service installer](src/install.ps1) |

## Build the Windows drivers

Install the Visual Studio C++ tools, Windows SDK and x64 Windows Driver Kit (WDK 10.0.26100.0). From the repository root, set the Visual Studio path for your installation and build the transport you need.

```powershell
$env:ND_VS_DIR = 'C:\Program Files\Microsoft Visual Studio\2022\Community'
.\src\driver\build_d2.cmd --unsigned --optimized
.\src\driver\build_d2.cmd --rdma-native --unsigned --optimized
```

The outputs are `src\driver\sym\d2\nvmeofnd2.sys` (TCP) and `src\driver\sym\rdma\nvmeofrdma.sys` (RDMA). Package the selected driver with its INF and catalog, sign it with a test certificate trusted by the Windows test machine, and enable test signing on that machine. [Packaging script](tools/package_nvmetcp_test.ps1)

For F5, install Rust for x64 MSVC, extract the NetworkDirect 2.0.1 SDK and run `.\src\run_f5.ps1 -BuildOnly -NetworkDirectSdk 'C:\sdk\NetworkDirect'`. The STag smoke test and F3 through F7 share the Rust adapter query. Both F5 file backends check the registration ceiling before allocating their memory. The SDK root contains `include` and `lib\x64`. [NetworkDirect SDK](https://www.nuget.org/packages/NetworkDirect/2.0.1)

## Inspect an RDMA adapter and measure the link

Build the Rust tool on Windows with the x64 MSVC Rust toolchain and the SDK above. The probe lists each NDv2 address, its adapter ID, memory and queue limits, and advertised read credits.

```powershell
cd rust/nd-transport
$env:NETWORKDIRECT_SDK = 'C:\sdk\NetworkDirect'
cargo build --release --locked
.\target\release\nd-transport.exe probe --json
```

The same executable runs a two-sided Send/Receive latency or throughput test between two IPv4 addresses. A cabled dual-port workstation can verify the path using RDMA counters on each port. [Commands and measurement definitions](TESTING.md#rust-networkdirect-transport)

## Mount a namespace

1. Obtain the target IPv4 address, port and subsystem NQN. Set them and a persistent host UUID with the configuration script. TCP uses NSID 1. For RDMA, also pass the initiator NIC's address with `-RdmaLocalAddress` and select the namespace with `-NamespaceId`. [Configuration script](tools/set_nvmetcp_target.ps1)
2. From an elevated prompt in the signed package directory, install the matching adapter. Update the bound driver when an adapter already exists. [TCP setup](evidence/nvmetcp-perf-2026-11-28.md#repeat-the-comparison) · [RDMA setup](evidence/native-rdma-storport-2026-11-29.md#build-and-test-on-an-rnic) · [Legacy TCP upgrade](evidence/windows-tcp-upgrade-2026-11-29.md)
3. Run `Get-Disk | Select-Object Number, FriendlyName, UniqueId, Size, OperationalStatus`. Match the identifier and size to the export before bringing the disk online. Mount an existing filesystem directly. Use a disposable namespace for formatting tests and one writable host per ordinary NTFS volume.

## Documentation

- [Test results and benchmarks](TESTING.md) — physical adapters, software transports, Linux interoperability and the limits of each test.
- [Local VHD mount](src/mount_nvmeof.ps1) — copy a namespace to a local VHD and write changes back on unmount.
- [Design notes](DESIGN.md) and [kernel driver development history](KERNEL-NVMEOF-STATUS.md).

Project code is available under the Apache License 2.0. [License](LICENSE) · [Notices](NOTICE) · [Third-party material](THIRD-PARTY.md) · [Commercial use](COMMERCIAL.md)
