# NVMe-oF for Windows — test results / 实测记录

[Project overview](README.md) · [中文项目介绍](README.zh-CN.md) · [中文实测记录](#中文实测记录)

## What has been verified

| Connection under test | Observation | Report |
| --- | --- | --- |
| Native Windows NVMe/TCP → Linux `nvmet-tcp` | Windows Server 2025 mapped a 2 TiB + 32 MiB namespace. A reboot restored the drive letter. After Windows took the disk offline, Linux independently verified the NTFS file on a partition above 2 TiB. | [Large namespaces and PnP](evidence/windows-kernel-parity-2026-11-29.md) |
| Native Windows NVMe/RDMA → Windows F5, physical two-port loop | Driver 0.1.0.3 mapped an 80 MiB file over the two cabled ports of one ConnectX-3 Pro in one workstation. A 128 KiB FUA write was visible to the target before Flush. Windows mounted GPT/NTFS. With the disk offline, F5 was restarted. The driver reconnected automatically, the disk came back online and the NTFS file matched an independent read of the backing image. | [Hardware results and hashes](evidence/native-rdma-connectx3-2026-11-29.md) |
| Windows StorPort → Windows F5 on a second machine, software transport | The guest mounted NTFS above 2 TiB, rejected a different same-size image on reconnect, and recovered the original drive letter and file hash when the correct image returned. The two machines exchanged data through the project's software test transport. | [Two-host test](evidence/windows-to-windows-rdma-2026-11-29.md) |
| Shared RDMA host code → Linux `nvmet-rdma`, Soft-RoCE | The Linux verbs harness exercised the protocol code used by the Windows driver. Identify, a keyed 64 KiB FUA write, Flush, readback and Keep Alive passed. | [Harness and Linux transcript](evidence/native-rdma-storport-2026-11-29.md) |
| Windows user-mode F5 ↔ Linux RDMA | F5 connected to a Linux target. A Linux initiator also connected to the Windows F5 target. With the F5 iSCSI bridge, Windows mounted a Linux 1 TB SSD read-only as `E:`. | [Interoperability guide](INTEROP_F5.en.md) · [1 TB disk evidence](EVIDENCE-1TB.md) |
| Legacy Windows TCP loopback upgrade | After upgrading to 1.0.3.1, two root adapter instances exposed one NTFS volume. The original `Z:` drive and file hash returned after the disk was taken offline, the local target stopped, and the workstation restarted. A separate VM shutdown with the volume and local target online did not complete within the observation window. | [Workstation and VM upgrade records](evidence/windows-tcp-upgrade-2026-11-29.md) |

The physical loop negotiated 40 Gb/s. Native Windows RDMA disk mapping to a separate physical Linux host, throughput and latency relative to Linux, and recovery after cable loss remain unverified. The native RDMA driver issues one command at a time on one I/O queue. [Implementation limits](evidence/native-rdma-storport-2026-11-29.md#implementation-and-limits)

## 中文实测记录

| 测试路径 | 结果与原始记录 |
| --- | --- |
| Windows 原生 NVMe/TCP → Linux | Windows Server 2025 映射了 2 TiB + 32 MiB 的命名空间，重启后恢复盘符。Windows 将磁盘脱机后，Linux 独立校验了起始位置超过 2 TiB 的 NTFS 分区中的文件。[大容量与即插即用测试](evidence/windows-kernel-parity-2026-11-29.md) |
| Windows 原生 NVMe/RDMA → Windows F5，物理回环 | 同一台工作站上的 ConnectX-3 Pro 双端口线缆直连。0.1.0.3 驱动映射了 80 MiB 文件盘，完成 128 KiB FUA 写入、Flush 和 NTFS 挂载。磁盘脱机后重启 F5，驱动自动重连，磁盘重新联机，卷内文件与直接从后端镜像提取的文件哈希一致。[真机测试](evidence/native-rdma-connectx3-2026-11-29.md) |
| Windows → 另一台 Windows，软件测试传输 | 客机挂载了位于 2 TiB 以上的 NTFS 分区。断线后换上相同容量的另一份镜像，驱动拒绝连接。换回原镜像，盘符和文件校验值均恢复。[双机测试](evidence/windows-to-windows-rdma-2026-11-29.md) |
| 共用的 RDMA 主机协议代码 → Linux Soft-RoCE | Linux 测试程序通过 verbs 驱动共用的协议代码，完成 Identify、64 KiB FUA 写入、Flush、读回及 Keep Alive。[Linux 测试记录](evidence/native-rdma-storport-2026-11-29.md) |
| Windows 用户态 F5 ↔ Linux RDMA | Windows 和 Linux 分别充当发起端，两种方向都完成互操作。1 TB SSD 实验使用 F5 iSCSI 桥，在 Windows 上以只读方式挂载为 `E:`。[互操作指南](INTEROP_F5.md) · [1 TB 实盘记录](EVIDENCE-1TB.md) |
| 旧版 Windows NVMe/TCP 回环盘升级 | 升级到 1.0.3.1 后，两个根设备实例只暴露一个 NTFS 卷。实机将盘脱机、停止本地目标后正常重启，原 `Z:` 盘和文件校验值均恢复。另一次虚拟机测试在卷和目标在线时关机，未在观察时间内完成。[升级记录](evidence/windows-tcp-upgrade-2026-11-29.md) |

上述物理回环的 40 Gb/s 是网口协商速率。Windows 原生 RDMA 驱动跨物理主机映射 Linux 磁盘、与 Linux 的吞吐和延迟对比、拔线后的恢复仍待实测。当前原生 RDMA 驱动在一条 I/O 队列上逐条执行命令。[实现范围](evidence/native-rdma-storport-2026-11-29.md#implementation-and-limits)

## TCP benchmarks / TCP 性能

Both initiators connected to the same Linux target over VirtIO using one NVMe/TCP I/O connection. The figures below are medians from two fio runs at queue depth 32. Windows driver revision `0e79798`. 两端使用同一 Linux 目标。表中为队列深度 32 时两轮顺序 I/O 测试的中位数，单位均为 MiB/s。[Workload, latency and full results / 测试配置、延迟与完整结果](evidence/nvmetcp-perf-2026-11-28.md#combined-build)

| I/O size | Windows read / 读 | Linux read / 读 | Windows write / 写 | Linux write / 写 |
| --- | ---: | ---: | ---: | ---: |
| 4 KiB | 270.31 | 479.80 | 227.09 | 505.98 |
| 1 MiB | 1,910.21 | 2,366.70 | 1,414.59 | 1,591.01 |

## Reproduce the software checks / 复现软件测试

From the repository root, build F5 with the NetworkDirect SDK as described in the README. The last command uses Python 3 and creates temporary backing files. 在仓库根目录按首页说明编译 F5 后运行以下命令，最后一项使用 Python 3 创建临时磁盘镜像。[Build instructions](README.md#build-the-windows-drivers) · [编译说明](README.zh-CN.md#编译-windows-驱动)

```powershell
.\src\run_wire.ps1 -Suite tcp
.\src\run_wire.ps1 -Suite ndk
.\src\f5_interop.exe -simconnect
python tests/ndk/test_windows_peer.py src/f5_interop.exe
```

The StorPort RAM fixture exercises NTFS and completion-error recovery in a test-signing VM. The manual CI workflow runs the software suites and can build both unsigned miniports with `build_nvmetcp` enabled. 内存盘测试可在启用测试签名的虚拟机中验证 NTFS 和异常完成后的恢复。手动 CI 可运行软件测试，并同时编译两个未签名内核驱动。[VM procedure / 虚拟机测试](evidence/rdma-storport-sim.md) · [GitHub Actions workflow](.github/workflows/ci.yml)

## Rust file target / Rust 文件目标端

The Windows-only Rust fixture uses one admin queue and one I/O queue over an IPv4 loopback stream. It opens the same file images as F5 and preserves the namespace UUID for an existing valid image. The optional F5 build uses the Rust image backend for its file operations and retains the NetworkDirect queue and command implementation in C++. Rust 模拟目标端只能从本机 IPv4 回环访问。可选的 F5 构建用 Rust 读写镜像，NetworkDirect 队列和命令处理仍由 C++ 负责。

Run from the repository root on x64 Windows with Rust MSVC and the F5 build prerequisites. The two Python tests use temporary images. 以下命令在 x64 Windows 仓库根目录运行，两个 Python 测试只使用临时镜像。[F5 build prerequisites](README.md#build-the-windows-drivers)

```powershell
cargo rustc --manifest-path rust/f5-target/Cargo.toml --locked --release --target x86_64-pc-windows-msvc --bin f5-target -- -C target-feature=+crt-static
$rustPeer = 'rust/f5-target/target/x86_64-pc-windows-msvc/release/f5-target.exe'
python tests/ndk/test_windows_peer.py $rustPeer
.\src\run_f5.ps1 -BuildOnly -NetworkDirectSdk 'C:\sdk\NetworkDirect'
python tests/ndk/test_rust_peer.py $rustPeer --compare src/f5_interop.exe
.\src\run_f5.ps1 -BuildOnly -RustFileBackend -NetworkDirectSdk 'C:\sdk\NetworkDirect'
python tests/ndk/test_windows_peer.py src/f5_interop_rust_file.exe
```

The 2 MiB and 64 MiB software regressions passed against both Rust-backed targets. Additional testing verified read/write above 2 TiB, FUA readback from the backing file, adjacent sectors, disk identity across restart and rejection of stale queue connections in the standalone Rust target. The optional F5 build linked NetworkDirect 2.0.1. The available Windows host reached the adapter-open call with no usable adapter at its loopback address. Physical RDMA data transfer with the Rust backend is pending. 两种 Rust 后端都通过了软件回环和大容量测试。真实网卡上的传输和性能仍待实测。

### Windows StorPort guest verification / Windows 内核测试

On 2026-11-29 a Windows Server 2025 guest on PVE used the test-signed StorPort driver with the software NDK provider fixture. It connected to the standalone Rust peer through the guest's IPv4 loopback. The ordinary dynamic Rust build failed to start on the clean guest without the Visual C++ runtime, so the tested executable used a static MSVC runtime.

The kernel enumerated one new 80 MiB Windows disk and read the marker seeded in the scratch image. A 32 KiB SCSI FUA write matched an independent read of the backing image before SCSI Flush. The guest initialized GPT and NTFS on the scratch disk, flushed a file, and verified its SHA-256. After the disk was taken offline and the Rust process restarted, the driver reopened the controller with status 0. The same disk UniqueId and NTFS file checksum were observed after bringing the disk online.

PVE 上的 Windows Server 2025 通过测试签名的 StorPort 驱动和软件 NDK 提供程序，实际挂载了 Rust 导出的 80 MiB 磁盘。测试覆盖了 GPT/NTFS、32 KiB FUA 在显式 Flush 前的独立读回，以及重启 Rust 进程后的自动重连。重连前后的磁盘 UniqueId 和文件校验值一致。上面的命令使用静态 CRT，供缺少 Visual C++ 运行库的测试机使用。

| Guest test artifact | SHA-256 |
| --- | --- |
| Statically linked Rust peer | `E49D07713067A95CF57DF8A240F5CFE4002EA1C2B2FEA97A2A00AE1A6E9D62F8` |
| Windows software NDK fixture driver | `48BFF7E57B1419DA75ED7E9A1467BF6445A72C6619B236B8F60C7B3D32959855` |
| Flushed file and readback after reopening | `5AEFBA1D7CF327A632662A05ECE2DF98102597982CCF730567C2EF81C4062C4A` |

### Shared namespace commands / 共用的命名空间命令

The Rust peer and the optional F5 build share LBA and transfer-length validation for Read, Write and Write Zeroes. F5 fetches a correctly sized DSM range list through its existing NetworkDirect queue. For a streamed file, the Rust backend checks every descriptor before applying deallocation. The F5 transport, async completion handling and small-image cache use the existing C++ path.

The original C++ F5, the Rust-backed F5 and the standalone Rust peer passed the Windows software tests. These include an out-of-range second DSM descriptor that must leave the first range intact, a range-level AD bit without a command-level deallocation request, and a 256-descriptor list. With the software NDK fixture in the Windows guest, the rebuilt F5 also passed NTFS, FUA readback, disk identity and automatic reconnection after a target restart. The executable tested in the guest had SHA-256 `AD0FEA134503E85690C457867F40A355F994ED2B4F4D79B722D5DE8B5C5640DA`.

独立 Rust 目标端与可选 F5 构建共用读写和 Write Zeroes 的 LBA、长度验证。对于流式镜像，F5 的 NetworkDirect 队列接收 DSM 描述符后，由 Rust 逐项验证并执行清零。三种构建均通过 DSM 和高地址回归测试，接入 Rust 的 F5 也再次通过了 Windows 内核模拟通道的挂盘和重连测试。

### Physical RDMA acceptance / 物理 RDMA 验收

Hardware acceptance for the Rust backend starts with a disposable namespace on the ConnectX-3 Pro cable loop. Verify NTFS read/write, FUA/Flush, unchanged disk identity after a target restart, and compare throughput and p99 latency with the C++ backend on the same topology. After that, the next C++ components to port are the NetworkDirect target queue adapter, the user-mode initiator and the iSCSI bridge. Use the current C++ executables and regression suites as references for each port.

下一轮在 ConnectX-3 Pro 线缆回环上用临时镜像验证 NTFS 读写、FUA、Flush 和目标进程重启后的磁盘标识，并在同样的配置下对比 C++ 后端的吞吐和 p99 延迟。后续依次迁移目标端的 NetworkDirect 队列适配、用户态发起端和 iSCSI 桥，每一步用现有 C++ 版本做回归对照。
