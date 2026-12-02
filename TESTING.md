# NVMe-oF for Windows — test results / 实测记录

[Project overview](README.md) · [中文项目介绍](README.zh-CN.md) · [中文实测记录](#中文实测记录)

## Rust NetworkDirect transport

Build the tool from `rust/nd-transport` as described in the README. Run the same executable on each Windows endpoint. Replace the two addresses with NDv2 addresses reported by `probe`. Start the server first. Both commands below use the same transfer settings.

```powershell
$nd = '.\target\release\nd-transport.exe'
& $nd probe --local 192.168.100.2 --require --json
& $nd server --local 192.168.100.2 --port 57420 --mode throughput --size 65536 --depth 16 --warmup 32 --iterations 4096 --json
# On the peer
& $nd client --local 192.168.100.3 --peer 192.168.100.2 --port 57420 --mode throughput --size 65536 --depth 16 --warmup 32 --iterations 4096 --json
```

- **Inventory** includes IPv4 and IPv6 addresses, scoped link-local IPv6 addresses, every `ND2_ADAPTER_INFO` field, and prerequisite flags derived from those fields. Multiple addresses can refer to one adapter. The JSON status is `complete`, `empty`, `partial` or `error`. An empty inventory succeeds by default. `--require`, an unmatched explicit address, or a provider query failure produces a nonzero exit. `AdapterId` is hexadecimal text. Use a JSON reader that preserves unsigned 64-bit integers for exact comparisons of `MaxRegistrationSize` and `MaxWindowSize`. A driver’s advertised read limits and a successful operation are separate observations.
- **Latency** uses `--mode latency --depth 1`. Each sample times one full request and a same-sized reply. The client reports nearest-rank p50 and p99 in nanoseconds. The responder validates the full request before replying.
- **Throughput** reports client-to-server DATA bytes divided by elapsed time through acknowledgment. Each DATA message includes a 32-byte benchmark header. The receiver checks its sequence and payload and returns a 64-byte acknowledgment per window. The numerator excludes acknowledgments, warm-up and connection management. Divide bytes/s by 1,000,000,000 for GB/s or multiply by 8 first for Gb/s. Both benchmarks use registered memory buffers.
- On a dual-port Windows host, run the following from the same crate directory. The script checks both bound addresses and endpoint results. Both ports must record bidirectional RDMA traffic and the forward byte counters must cover every measured DATA byte. A latency run also checks the return volume. Choose a fresh output directory for each run. Two separate computers can run the server and client commands individually.

```powershell
..\..\tests\nd-transport\loopback.ps1 -Program $nd -ServerAddress 192.168.100.2 -ClientAddress 192.168.100.3 -Port 57420 -Mode throughput -Size 65536 -Depth 16 -Iterations 4096 -Warmup 32 -OutputDirectory .\nd-run-01
```

To test failure handling, run `..\..\tests\nd-transport\recovery.ps1` with the same `-Program`, `-ServerAddress`, `-ClientAddress` and `-Port` and a fresh `-OutputDirectory`. It checks a listener timeout and a handshake mismatch. It then ends its own client after observing at least 8 MiB on the receiver and verifies a new transfer on the same port. To compare the Rust inventory with a separately compiled C SDK client, run `python ..\..\tests\nd-transport\check_sdk_abi.py --probe target\release\nd-transport.exe` from an x64 Visual Studio developer shell.

The STag smoke test uses the Rust query to print window, read and private-data limits. F3, F4, F5, F6 and F7 use it for their registration-size checks. The five `run_f*.ps1` entry points listed here accept `-BuildOnly`. Set `ND_NDUTIL_INC` and `ND_NDUTIL_LIB` to the SDK’s `include` and `lib\x64` directories for the milestone builds. The standalone completion-queue test also builds directly against the SDK. [Shared Rust build](src/build_nd_rust.ps1) · [STag build](src/build_stag.ps1)

微软 USB4 NDv2 提供程序 v0.1.1 支持双边 Send/Receive，并将双向读额度报告为零。基准为注册内存做页对齐，使用二次幂深度的完成队列，以零读额度协商连接。USB4 双机实测、单边 RDMA Read/Write 和 StorPort 磁盘性能各自需要对应的验证环境。[USB4 内存注册约束](https://github.com/microsoft/windows-usb4-rdma/blob/v0.1.1/src/ndprov/ndprov.cpp#L1092-L1108) · [USB4 适配器能力](https://github.com/microsoft/windows-usb4-rdma/blob/v0.1.1/src/ndprov/ndprov.cpp#L4375-L4388) · [完成队列深度](https://github.com/microsoft/windows-usb4-rdma/blob/v0.1.1/src/ndprov/RdmaIoctl.h#L226) · [ConnectX-3 Pro hardware results](evidence/nd-transport-connectx3-2026-11-29.md)

## What has been verified

| Connection under test | Observation | Report |
| --- | --- | --- |
| Native Windows NVMe/TCP → Linux `nvmet-tcp` | Windows Server 2025 mapped a 2 TiB + 32 MiB namespace. A reboot restored the drive letter. After Windows took the disk offline, Linux independently verified the NTFS file on a partition above 2 TiB. | [Large namespaces and PnP](evidence/windows-kernel-parity-2026-11-29.md) |
| Native Windows NVMe/RDMA → Windows F5, physical two-port loop | Driver 0.1.0.3 mapped an 80 MiB file over the two cabled ports of one ConnectX-3 Pro in one workstation. A 128 KiB FUA write was visible to the target before Flush. Windows mounted GPT/NTFS. With the disk offline, F5 was restarted. The driver reconnected automatically, the disk came back online and the NTFS file matched an independent read of the backing image. | [Hardware results and hashes](evidence/native-rdma-connectx3-2026-11-29.md) |
| Windows StorPort → Windows F5 on a second machine, software transport | The guest mounted NTFS above 2 TiB, rejected a different same-size image on reconnect, and recovered the original drive letter and file hash when the correct image returned. The two machines exchanged data through the project's software test transport. | [Two-host test](evidence/windows-to-windows-rdma-2026-11-29.md) |
| Shared RDMA host code → Linux `nvmet-rdma`, Soft-RoCE | The Linux verbs harness exercised the protocol code used by the Windows driver. Identify, a keyed 64 KiB FUA write, Flush, readback and Keep Alive passed. | [Harness and Linux transcript](evidence/native-rdma-storport-2026-11-29.md) |
| Windows user-mode F5 ↔ Linux RDMA | F5 connected to a Linux target. A Linux initiator also connected to the Windows F5 target. With the F5 iSCSI bridge, Windows mounted a Linux 1 TB SSD read-only as `E:`. | [Interoperability guide](INTEROP_F5.en.md) · [1 TB disk evidence](EVIDENCE-1TB.md) |
| Windows user-mode F5 → Rust-backed Windows F5, physical two-port loop | Three 128 MiB write/read rounds passed over the ConnectX-3 Pro cable loop. The backing file and initiator readback matched, and RDMA receive and transmit counters increased on both ports. | [C++ and Rust comparison](#physical-rdma-acceptance--物理-rdma-验收) |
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
| Windows 用户态 F5 → 接入 Rust 的 Windows F5，物理回环 | 在 ConnectX-3 Pro 线缆回环上完成三轮 128 MiB 写入和读回。镜像和读回文件的 SHA-256 一致，两个端口的 RDMA 收发计数均增长。[C++ 与 Rust 对照](#physical-rdma-acceptance--物理-rdma-验收) |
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

The standalone Windows Rust fixture uses one admin queue and one I/O queue over IPv4 loopback. It opens F5 images and preserves their namespace UUID. In the native F5 build selected by `-RustFileBackend`, Rust posts target I/O requests and sends NVMe replies. Both initiator and target use Rust to poll the NetworkDirect completion queue and retain out-of-order results. C++ still creates the registered region and queue pairs and dispatches completed commands. [Rust target queue](rust/f5-target/src/io_ring.rs) · [Completion handling](rust/f5-target/src/completions.rs)

12 月 2 日，针对新版完成队列，两种构建用同一个 SDK 测试程序覆盖了乱序完成、取消、超时后的结果保留、暂存区满和队列复用。Windows 文件目标与 PVE 上的 Linux 测试客户端通过 `-simpeer` 软件传输完成四轮读写，每轮 64 MiB。前三轮在同一会话内刷盘并读回。第四轮刷盘后断开，在同一个 Windows 目标进程上重新建立管理和 I/O 队列，再读回整盘。四轮的源数据、Windows 镜像和 Linux 读回 SHA-256 均一致。物理 RDMA 的早期测试对应此前的构建。

Run from the repository root on x64 Windows with Rust MSVC and the F5 build prerequisites. The two Python tests use temporary images. 以下命令在 x64 Windows 仓库根目录运行，两个 Python 测试只使用临时镜像。[F5 build prerequisites](README.md#build-the-windows-drivers)

```powershell
cargo rustc --manifest-path rust/f5-target/Cargo.toml --locked --release --target x86_64-pc-windows-msvc --bin f5-target -- -C target-feature=+crt-static
$rustPeer = 'rust/f5-target/target/x86_64-pc-windows-msvc/release/f5-target.exe'
python tests/ndk/test_windows_peer.py $rustPeer
.\src\run_f5.ps1 -BuildOnly -NetworkDirectSdk 'C:\sdk\NetworkDirect'
python tests/ndk/test_rust_peer.py $rustPeer --compare src/f5_interop.exe
.\src\run_f5.ps1 -BuildOnly -RustFileBackend -NetworkDirectSdk 'C:\sdk\NetworkDirect'
.\src\f5_interop_rust_file.exe -simconnect
python tests/ndk/test_windows_peer.py src/f5_interop_rust_file.exe --bulk
```

On December 2, 2026, the in-process provider exercised four 32-slot queues in both native F5 builds. All four used the same command IDs and distinct 64 KiB data blocks. The test also interleaves a DSM range list with reads, reuses a response slot with a local SEND outstanding, and rejects a partially posted receive ring. A separate single-queue file test wrote 128 MiB to each target in 64 KiB chunks and issued Flush. The input, independently opened image and initiator readback all had SHA-256 `63cf5259051ea576078c8926cc8f541c0faa976c2cfee972991b5f68affe2777`. Both builds subsequently passed file readback and four-queue interop on the cabled ConnectX-3 Pro. The Rust target also accepted a fresh connection on the same port after an interrupted write. [December hardware results](evidence/f5-rust-queue-connectx3-2026-12-02.md) The November measurements below cover the earlier Rust file backend with C++ queue submission. [Physical adapter measurements](#physical-rdma-acceptance--物理-rdma-验收)

12 月 2 日，两种 F5 构建各通过 12 轮四队列、每队列 32 个在途命令的软件回归。单队列文件测试分别写入 128 MiB，刷盘后独立读取镜像，并校验发起端读回的数据。两种构建也在稀疏镜像的 LBA `4294969344` 处完成 4 KiB FUA 写入，直接读取镜像验证了数据和前后相邻扇区，再通过 NVMe 读回核对。同日，ConnectX-3 Pro 的双口线缆回环验证了 Rust 队列提交、四队列并发及写入中断后重新建连。[物理验收与逐轮数据](evidence/f5-rust-queue-connectx3-2026-12-02.md)

Repeated discovery and I/O sessions on one physical listener now have an opt-in hardware regression. It checks queue use, payloads and the controller count after idle shutdown. [Session soak and recovery results / 长测与恢复结果](evidence/f5-stability-connectx3-2026-12-02.md)

An independent gigabit Windows workstation also ran NVMe/TCP file verification against a Linux guest and served the Rust-backed F5 software peer to a Linux test initiator. [Cross-host paths, checks and hashes / 跨机传输与校验](evidence/f5-cross-host-gigabit-2026-12-02.md)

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

On 2026-11-29, a Windows workstation tested the C++ F5 target and the F5 target linked with the Rust file backend at revision `1b7736b`. Its two cabled ConnectX-3 Pro ports negotiated 40 Gb/s. The targets used the same NetworkDirect SDK 2.0.1 and the same user-mode F5 initiator. Each round wrote and read a fresh 128 MiB file-backed namespace using 64 KiB sequential I/O, one I/O queue and one outstanding command. The image size exceeds F5's 48 MiB in-memory cache threshold and exercises each backend's streamed file I/O. Throughput includes initiator file I/O and the final flush of the target namespace on writes or of the local dump file on reads. The initiator timed each of the 2,048 read or write commands from submission to completion, then calculated the nearest-rank p50 and p99 for that operation.

2026-11-29 在同一台 Windows 工作站上，用 ConnectX-3 Pro 双端口线缆回环对比原 C++ F5 和接入 Rust 文件后端的 F5。两边使用同一个用户态发起端，每轮用全新的 128 MiB 文件盘，超过 48 MiB 的内存缓存阈值，实际执行两个后端的流式文件 I/O。测试按 64 KiB 顺序读写，单队列、队列深度 1。吞吐计入发起端文件 I/O 和最后一次刷盘，写入刷目标镜像，读取刷本地读回文件。每次读写命令从提交到完成单独计时。

| Round / 轮次 | File backend / 文件后端 | Write / 写 (MiB/s) | Read / 读 (MiB/s) | Write p50 / p99 (µs) | Read p50 / p99 (µs) |
| ---: | --- | ---: | ---: | ---: | ---: |
| 1 | C++ | 136.659 | 172.457 | 77 / 169 | 68 / 185 |
| 2 | Rust | 146.922 | 177.641 | 81 / 197 | 65 / 171 |
| 3 | Rust | 127.239 | 78.266 | 79 / 178 | 69 / 201 |
| 4 | C++ | 171.447 | 165.670 | 78 / 167 | 70 / 199 |
| 5 | C++ | 164.817 | 174.160 | 82 / 220 | 65 / 161 |
| 6 | Rust | 147.886 | 176.000 | 83 / 211 | 68 / 176 |
| Median / 中位数 | C++ | 164.817 | 172.457 | 78 / 169 | 68 / 185 |
| Median / 中位数 | Rust | 146.922 | 176.000 | 81 / 197 | 68 / 176 |

The backing image after Flush and the initiator readback matched the seed SHA-256 `F6A7532D980DE96FEE30D3882A5316FFF51B7880961100D99F3C5ECD4C7C5837` in every round. Both ports recorded increased RDMA receive and transmit octets for every operation. The Rust median write throughput was 10.9% lower. One Rust read round reached only 78.266 MiB/s, and the cause remains unverified. 写完 Flush 后独立校验镜像，再校验发起端读回文件，六轮校验均一致。每次测试两个物理端口的 RDMA 收发计数均增长。Rust 写入中位数低 10.9%，其中一次读取仅 78.266 MiB/s，原因待查。

| Physical test artifact / 实测文件 | SHA-256 |
| --- | --- |
| C++ F5 target | `9D52683C084779DEFBA36B497E04509D09560AB88BAE156B1B25BD2DDE92BDFB` |
| F5 target with Rust file backend | `AD0FEA134503E85690C457867F40A355F994ED2B4F4D79B722D5DE8B5C5640DA` |
| F5 initiator with command timings | `D248BD259DE9973A445208B63E02DEA0410D4866E1696D4187865D558F174B08` |

Native StorPort mounting, FUA readback and NTFS recovery against the Rust-backed target passed in the software NDK guest. The physical repeat is pending because the prior RDMA driver package removal requires a workstation restart. The remaining C++ migration stages are the NetworkDirect target queue adapter, the user-mode initiator and the iSCSI bridge.

接入 Rust 的 F5 已通过虚拟机里的 StorPort 挂盘、FUA 读回和 NTFS 恢复测试。实体机正在等待重启以完成旧 RDMA 驱动卸载，之后才能复测这些场景。后续 C++ 迁移依次覆盖目标端的 NetworkDirect 队列适配、用户态发起端和 iSCSI 桥。

### Copy timing and long-tail stalls / 传输计时与长尾

The follow-up used the same 128 MiB workload, adapters and file backends. With the original copy client, ten rounds per backend produced median write throughput of 176.540 MiB/s for C++ and 175.587 MiB/s for Rust. Median read throughput was 165.567 and 167.464 MiB/s, respectively. In a 32.588 MiB/s C++ read, 3.250 s elapsed outside the timed NVMe commands, local file I/O and final flush. The original client printed an unbuffered progress line per MiB.

随后用相同的 128 MiB 负载给两个后端各跑十轮。写入吞吐中位数分别为 C++ 176.540 MiB/s、Rust 175.587 MiB/s，第一次测试中的 10.9% 差距未复现。一轮 C++ 读取降到 32.588 MiB/s，其中 3.250 秒落在 NVMe 命令、本地文件读写和最终刷盘的计时区间之外。原发起端每传输 1 MiB 输出一行无缓冲进度。

The next 24 rounds interleaved the original client and a client that printed progress at most once per second. Both used the same target executables and measured command time, initiator file I/O, transfer time and the final flush separately. Each row gives the medians across six 128 MiB rounds. Command p99 covers command submission through completion. The transfer interval ends before the final flush, which is included in end-to-end throughput.

后续交错跑了 24 轮，对比原发起端和将进度限制为每秒一次的版本。表中每项为六轮的中位数。传输时间单列，端到端吞吐计入最后一次刷盘，命令 p99 记录从提交到完成的延迟。

| File backend / 文件后端 | Progress / 进度输出 | Write / read transfer (ms) | Write / read end-to-end (MiB/s) | Write / read command p99 (µs) |
| --- | --- | ---: | ---: | ---: |
| C++ | Per MiB / 每 MiB | 620.3 / 665.2 | 143.8 / 98.7 | 166.5 / 178.0 |
| C++ | Rate limited / 每秒 | 223.5 / 246.2 | 254.0 / 176.7 | 189.0 / 165.0 |
| Rust | Per MiB / 每 MiB | 611.0 / 672.3 | 148.9 / 165.5 | 169.5 / 165.0 |
| Rust | Rate limited / 每秒 | 223.3 / 273.1 | 236.5 / 154.7 | 182.0 / 190.0 |

After the progress change, the median time outside commands and local file I/O within the transfer interval dropped from 395–406 ms to 0.19–0.26 ms. In the rate-limited runs, target file write p99 medians were 119 µs for C++ and 118.5 µs for Rust. The slowest C++ write spent 4.061 s in the target file flush. The slowest Rust read spent 1.412 s flushing the local dump after transferring data in 281 ms. The end-to-end read median for Rust fell in this run as the final flush varied.

限频后，传输区间内未归入命令或本地文件读写的中位耗时由 395–406 ms 降到 0.19–0.26 ms。目标端文件写入 p99 中位数为 C++ 119 µs、Rust 118.5 µs。最慢的 C++ 写入在目标文件刷盘阶段花了 4.061 秒。最慢的 Rust 读取用 281 ms 完成传输，随后本地读回文件刷盘花了 1.412 秒。本轮 Rust 读的端到端中位数受刷盘波动影响。

The release client now rate-limits intermediate progress, reports transfer and flush time, and returns failure if the final local dump flush fails. Six physical rounds with this build, three per backend, produced twelve timed copies. Both ports' physical RDMA byte counters increased in every transfer. All six backing images and corresponding readbacks matched the seed SHA-256. The profile logs have SHA-256 `EA4D8DF22530EC88572B24081848E4B7ACD43205A825C8FB7C4013B1159A5F51` and `83653E534CEF98A4A4FA7D35FE7DE5044BD19D63CBCA8F528EEB690CC574D5B3`.

正式版发起端分别报告传输和刷盘时间，本地读回文件刷盘失败会返回错误。正式构建通过物理回环上每种后端三轮、共十二次复制，两个端口的实际 RDMA 字节计数均增加，镜像和读回与源文件的 SHA-256 一致。

The production client also copied 512 MiB images in four spaced rounds, two per backend. All eight writes and reads had the expected final 100% progress line, intermediate progress within the rate limit, matching SHA-256 and physical RDMA activity on both ports.

正式构建另分四轮复制 512 MiB 文件盘，每种后端两轮。八次传输均通过中途进度限频、最终 100% 进度、SHA-256 和双端口物理 RDMA 收发检查。

The physical loop also exercised a separate 2 TiB + 64 MiB sparse image for each backend. Four I/O queues connected. A 64 KiB FUA write and readback at LBA `0x100000800` passed with both targets. After Flush, an independent read of each backing file returned SHA-256 `1A414C4F3664D4F031E79F7708FB8110F2842D0E3AAEEEEF179535E357D732F1`. The two adjacent sectors remained zero and both cable ports recorded RDMA activity.

另用两份独立的 2 TiB + 64 MiB 稀疏镜像跑物理回环。C++ 和 Rust 后端均建立四条 I/O 队列，完成 LBA `0x100000800` 上的 64 KiB FUA 写入、读回及 Flush。独立读取两份镜像校验一致，相邻两个扇区保持为零，两路物理口均有 RDMA 收发。

### Large StorPort namespace and recovery / 大容量挂盘与重连

The Windows Server 2025 guest and the software NDK provider mounted the Rust-backed F5 namespace of 2 TiB + 64 MiB. At LBA `0x100000800`, a 32 KiB SCSI WRITE(16) with FUA matched an independent backing-file read before explicit Flush. READ(16) returned the same data. A 48 MiB NTFS partition at byte offset 2,199,027,449,856 mounted successfully.

The guest refused a different image of the same size with `STATUS_WRONG_VOLUME`. It then reopened the original target twenty times, each time retaining the disk UniqueId and the SHA-256 of the latest flushed NTFS file. For the offline-disk procedure, target restart to verified remount was 0.997–28.775 s. Most rounds took about 28 s, consistent with the 30 s idle heartbeat interval. The current native miniport also compiled with WDK 10.0.26100.0.

Windows Server 2025 客机通过软件 NDK 提供程序挂载接入 Rust 后端的 2 TiB + 64 MiB 命名空间。对 LBA `0x100000800` 执行 32 KiB WRITE(16) FUA，显式 Flush 前已从镜像独立读到对应数据，READ(16) 也校验一致。客机挂载了起始位置超过 2 TiB 的 48 MiB NTFS 分区。换成同容量的别份镜像时正确返回 `STATUS_WRONG_VOLUME`。原镜像完成二十次重连，保留同一磁盘标识及每轮已刷盘文件的校验值。原生 miniport 已用 WDK 10.0.26100.0 编译通过。

### Windows-to-Windows sustained test / Windows 双机持续验证

The guest mounted an 80 MiB NTFS disk exported by the current Rust-backed F5 build on another Windows machine. The software NDK provider used a loopback-only SSH forward between the two hosts. Before explicit SCSI Flush, the Windows target independently read the FUA payload from the backing file and matched its SHA-256. The guest then completed 140 file write, flush and checksum samples over 104 minutes and 17 seconds. Four target process restarts retained the same disk identifier, drive letter and most recent flushed file. From target restart acknowledgment to verified guest recovery, the four checks took 19.774–27.957 s.

Windows 客机挂载另一台 Windows 上由当前 Rust 后端导出的 80 MiB NTFS 盘。双机通过只监听回环地址的 SSH 转发和软件 NDK 通信。显式 SCSI Flush 之前，Windows 目标机独立读到 FUA 写入的数据，校验一致。客机在 104 分 17 秒内完成 140 次文件写入、刷盘和校验。四次目标进程重启均保留磁盘标识、盘符和最近已刷盘的文件。从目标重启确认到客机数据校验通过，四次用时 19.774–27.957 秒。

The target executable and guest log have SHA-256 `E85E42BB9A63E593B2C2A5F68729734ABBEACF9D3429BE3C6DD4F0B622FC9083` and `76DE1B25436B50FA01AA14E09A4178966FB80A0169A1538BAC3B99756A342BDA`, respectively.

### Recovery during active I/O / 活动 I/O 中断与恢复

The software NDK guest ran 4 KiB direct random I/O with fio 3.41 at application queue depth 8. In eight runs the target stopped after I/O was active and restarted after a five-second pause. Four read jobs and four write jobs completed with fio error zero. The original disk UniqueId, the durable marker file and the independent read test file retained their hashes. The test includes an explicit flush before interruption for the files whose hashes are compared.

软件 NDK 客机用 fio 3.41 运行 4 KiB 直接随机 I/O，应用队列深度为 8。确认 I/O 已开始后停止 F5，停五秒再启动。四轮随机读和四轮随机写均完成，fio 错误码全为 0。磁盘标识一致，故障前已刷盘的标记文件和独立的读取测试文件校验值均一致。

One read trial held the target down for 30 s and one write trial held it down for 55 s. In both cases fio remained active until the target returned. Both jobs then completed with error zero, and the original disk and the two protected checksums were verified again. An earlier trial that waited for fio to finish with the target still down obtained no fio completion record. Relaunching the original namespace restored the disk and its flushed marker. A bound on request completion during a sustained outage remains unverified.

另有一次读负载断开 30 秒、一次写负载断开 55 秒。两次 fio 都在目标恢复后才完成，错误码为 0，磁盘标识和两份受保护的文件校验一致。前一轮让目标持续停止时，等待期间未取得 fio 完成记录，重新启动原目标后才读回已刷盘的标记。目标持续不可达时，活动 I/O 能否限时结束仍待验证。
