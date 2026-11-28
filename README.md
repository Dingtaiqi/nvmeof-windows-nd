# NVMe over Fabrics for Windows

[简体中文](README.zh-CN.md)

Map an NVMe namespace as a Windows disk over TCP or RDMA. The native x64 initiators are StorPort miniports. Once a namespace appears in `Get-Disk`, Windows can mount its existing partitions and assign drive letters. The repository also includes **F5**, a user-mode NetworkDirect initiator and target that can export a Windows file as a namespace.

## Which path has been tested?

| Initiator and target | Verified result |
|---|---|
| **Windows StorPort → Linux `nvmet-tcp`** (`nvmeofnd2.sys`) | Windows Server 2025 mapped a 2 TiB + 32 MiB namespace. Windows and Linux independently read the same NTFS file above 2 TiB. The drive letter returned after reboot. [Linux target and PnP tests](evidence/windows-kernel-parity-2026-11-29.md) |
| **Windows StorPort → Windows F5 over physical RDMA** (`nvmeofrdma.sys` 0.1.0.3) | On Windows 11 Pro for Workstations, a cable joined the two ports of one ConnectX-3 Pro. Windows mapped an 80 MiB file, completed a 128 KiB force-unit-access (FUA) write and Flush, and mounted GPT/NTFS. After the disk was taken offline and F5 restarted, the driver reconnected automatically. The NTFS file read through Windows matched the copy independently extracted from the backing image. [Hardware results and hashes](evidence/native-rdma-connectx3-2026-11-29.md) |
| **Windows StorPort → a second Windows host over the software test transport** | The guest mounted NTFS above 2 TiB on an F5 file export. When presented with a different image of the same size, it rejected it. Restoring the original image recovered the drive letter and checksum. [Two-host test](evidence/windows-to-windows-rdma-2026-11-29.md) |
| **Windows user-mode F5 ↔ Linux RDMA** | The Windows initiator exchanged I/O with Linux `nvmet-rdma`, and a Linux initiator used the Windows F5 target. The iSCSI bridge also exposed a 1 TB Linux disk read-only to Windows. [F5 interoperability](INTEROP_F5.en.md) · [1 TB disk test](EVIDENCE-1TB.md) |

**Native RDMA to a separate physical Linux host remains to be verified.** The shared host protocol has exchanged data with Linux over Soft-RoCE. The Windows kernel driver currently supports one configured namespace per adapter and issues one command at a time on one I/O queue. The ConnectX-3 Pro ports negotiated 40 Gb/s. Native RDMA throughput, latency relative to Linux, and recovery after a cable interruption remain unmeasured. [Native driver design and test coverage](evidence/native-rdma-storport-2026-11-29.md)

## Build and test

Run these PowerShell commands from the repository root on x64 Windows with Visual Studio C++ tools. Set `ND_VS_DIR` to your Visual Studio installation. The kernel builds also require the Windows SDK and WDK (tested with 10.0.26100.0).

```powershell
$env:ND_VS_DIR = 'C:\Program Files\Microsoft Visual Studio\2022\Community'

.\src\run_wire.ps1 -Suite tcp
.\src\run_wire.ps1 -Suite ndk
.\src\driver\build_d2.cmd --unsigned --optimized
.\src\driver\build_d2.cmd --rdma-native --unsigned --optimized
```

The TCP build writes `nvmeofnd2.sys` to `src\driver\sym\d2`. The RDMA build writes `nvmeofrdma.sys` to `src\driver\sym\rdma`. For installation, create a catalog and sign the package with a test certificate trusted by your test-signing Windows host. The manual GitHub Actions workflow can also build unsigned x64 artifacts with the `build_nvmetcp` input enabled. [Packaging script](tools/package_nvmetcp_test.ps1) · [CI workflow](.github/workflows/ci.yml)

To build F5, extract Microsoft's NetworkDirect 2.0.1 SDK and pass the directory containing `include` and `lib\x64`. The following tests exercise a simulated connection and a file-backed target on fresh images. The file test requires Python 3. [NetworkDirect SDK](https://www.nuget.org/packages/NetworkDirect/2.0.1)

```powershell
.\src\run_f5.ps1 -BuildOnly -NetworkDirectSdk 'C:\sdk\NetworkDirect'
.\src\f5_interop.exe -simconnect
python tests/ndk/test_windows_peer.py src/f5_interop.exe
```

## Connect a Windows disk

| Transport | Configure the initiator | First installation |
|---|---|---|
| TCP | Use the Linux export's IPv4 address, port, subsystem NQN and a persistent host UUID with `tools\set_nvmetcp_target.ps1`. The standard TCP initiator uses NSID 1. | `devcon.exe install .\nvmeofndi2.inf 'root\nvmeofndi2'` |
| RDMA | Supply the same values plus `-RdmaLocalAddress` for the initiator's RDMA interface and `-NamespaceId` for the exported namespace. Windows needs a working kernel NDK provider. An F5 target needs a NetworkDirect v2 provider. | `devcon.exe install .\nvmeofrdma.inf 'root\nvmeofrdma'` |

Run the install command elevated from the matching signed package directory. For an **existing adapter**, update that device. Running a first-install command again creates another root device. Match the disk's capacity and UniqueId to the intended export before bringing it online. A namespace with existing partitions can be mounted directly. Use a disposable image for format and write tests, and one writer per ordinary NTFS volume. [TCP setup](evidence/nvmetcp-perf-2026-11-28.md#repeat-the-comparison) · [Windows F5 target and RDMA initiator commands](evidence/windows-to-windows-rdma-2026-11-29.md#connecting-two-windows-hosts-with-physical-rdma-adapters)

After installing the adapter, list Windows disks and compare the capacity and identifier with the export.

```powershell
Get-Disk | Select-Object Number, FriendlyName, UniqueId, Size, OperationalStatus
```

**Upgrading the legacy TCP loopback disk.** Version 1.0.3.1 fixes a divide-by-zero in worker timing statistics and keeps duplicate legacy adapters from exposing the same volume twice. In the verified upgrade from 1.0.0.0, the disk was taken offline and its local target stopped before a normal restart. The original NTFS volume returned and a pre-existing file matched the pre-upgrade backup. [Upgrade procedure and shutdown observation](evidence/windows-tcp-upgrade-2026-11-29.md)

## User-mode tools and performance

- **iSCSI bridge.** F5 can present a live RDMA namespace to the Windows iSCSI initiator. The bridge service defaults to read-only. Use a persistent iSCSI session for reconnection across service restarts. [Service installation](src/install.ps1) · [Removal](src/uninstall.ps1) · [Bridge evidence](EVIDENCE-1TB.md)
- **VHD workflow.** Download a namespace to a local image, mount it as a fixed VHD, then push changes and Flush on unmount. [Mount script and examples](src/mount_nvmeof.ps1)
- **TCP performance baseline.** In the published VirtIO comparison with one connection and sequential 1 MiB I/O at queue depth 32, Windows reached 1,910 MiB/s read and 1,415 MiB/s write. Linux reached 2,367 and 1,591 MiB/s on the same target. The report identifies the tested revision and contains the 4 KiB results, latency percentiles and fio parameters. [TCP benchmark](evidence/nvmetcp-perf-2026-11-28.md)

## Further reading

- Reproduce filesystem and error-recovery tests on a RAM-backed StorPort disk in a VM. [Simulator procedure](evidence/rdma-storport-sim.md)
- Trace the protocol design, hardware measurements and early driver milestones. [Design log](DESIGN.md) · [Kernel bring-up history](KERNEL-NVMEOF-STATUS.md) · [October roadmap](ROADMAP.md)

## License

Project code is licensed under Apache-2.0. Third-party materials carry their respective licenses. [License](LICENSE) · [Notices](NOTICE) · [Third-party materials](THIRD-PARTY.md) · [Commercial use](COMMERCIAL.md)
