# Windows NVMe-oF 开发路线

更新于 2026-12-02。F5 可选构建已用 Rust 提交目标端 I/O 操作，并为发起端和目标端处理完成队列的轮询、乱序和超时。新版已通过 SDK 对照和 Windows 与 Linux 的跨机软件传输回归。下一步迁移注册内存与队列的创建和释放，并在物理双口上复测新版。Windows 原生 StorPort 驱动通过物理 RDMA 网卡挂载独立 Linux 主机导出的盘，仍待双端硬件验收。[当前支持范围](README.zh-CN.md) · [历次测试记录](TESTING.md) · [2026 年 10 月路线图存档](https://github.com/Dingtaiqi/nvmeof-windows-nd/blob/7fd32c67e186273ff3e29cafe30ed8bf055e7839/ROADMAP.md)

## 已验收的起点

| 路径 | 已有证据与适用范围 |
| --- | --- |
| Windows 用户态 NDv2 | Rust 可枚举适配器并按本地地址绑定。微软 SDK 的独立 C 程序对照了四个地址的全部 22 个字段。ConnectX-3 Pro 同机双口完成 490 次连接，64 KiB、深度 16 的传输吞吐中位数为 2.705 GB/s。[传输报告及逐轮数据](evidence/nd-transport-connectx3-2026-11-29.md) |
| Windows F5 存储目标端 | 可选构建用 Rust 投递接收环、提交单边 RDMA 读写、编码并发送 NVMe 完成项。12 月 2 日在物理双口上完成两种构建各三轮 128 MiB 文件校验，并单独验证了四队列并发和 Rust 目标端中断后的同端口重连。[逐轮数据](evidence/f5-rust-queue-connectx3-2026-12-02.md) · [F5 回归与物理测试](TESTING.md#rust-file-target--rust-文件目标端) |
| Windows 原生 RDMA 磁盘 | StorPort 已在同机物理双口上挂载 Windows F5 的 NTFS 盘，目标进程重启后恢复。Windows 双机的软件 NDK 路径另有活动 I/O 恢复记录。内核实现当前使用一条 I/O 队列，每次执行一条命令。[物理挂盘](evidence/native-rdma-connectx3-2026-11-29.md) · [内核实现范围](evidence/native-rdma-storport-2026-11-29.md) · [双机记录](TESTING.md#windows-to-windows-sustained-test--windows-双机持续验证) |
| Windows 原生 TCP 磁盘 | 已在 Linux 目标上验证大容量命名空间、重启后恢复盘符，并有相同目标下的 Windows/Linux 发起端性能对照。后续驱动变更沿用这套负载回归。[大容量挂盘](evidence/windows-kernel-parity-2026-11-29.md) · [TCP 性能基线](evidence/nvmetcp-perf-2026-11-28.md) |

## 用户态 C++ 到 Rust 的迁移顺序

| 顺序 | 交付内容 | 怎样验收 |
| --- | --- | --- |
| 1. F5 目标端队列 | 保留现有 F5 命令行、文件镜像和默认构建。先让可选构建用 Rust 管理一条 I/O 队列的注册缓冲区、命令接收、数据操作和完成通知，再扩展到四条队列。复用已有的 NDv2 能力查询和文件后端。 | 用同一 C++ 发起端分别连接两种目标实现。单队列验证 Identify、读、写、FUA 和 Flush，四队列验证并发及完成项归属。每种实现写入 128 MiB，分别核对源、目标镜像和读回 SHA-256。传输中终止对端后，未完成请求须有明确结果，同端口可以重连。 |
| 2. F5 用户态发起端 | 迁移发现、建连、I/O 提交和完成处理。保留 `-discover`、`-push`、`-dump` 和 `-queues` 的现有用法。 | 在 Windows 上交叉运行 C++ 与 Rust 发起端、目标端，记录实际队列数和队列深度。连接 Linux `nvmet-rdma` 时分别验证 Identify、超过 32 位的 LBA、FUA、Flush 和断线后的写入结果，再由 Linux 独立读取测试后端校验。 |
| 3. iSCSI 桥 | 在 Rust 发起端通过存储互操作后，迁移 SCSI 命令映射与桥接会话，保留服务参数和默认只读行为。 | 用 Windows 自带的 iSCSI 发起端登录、枚举并挂载测试盘。确认默认只读模式拒绝写入，再对临时镜像启用写入，验证 Flush、重连和文件校验。服务停止后检查会话和磁盘卸载。 |

每一步先保留可对照的 C++ 路径。替换默认实现前，对同一工作负载交替运行两种构建，记录中位数、p99、每轮校验结果及刷盘耗时，复测出现回退的用例。F5 的存储测试还需覆盖单边 RDMA 数据操作，现有 `nd-transport` 基准测量双边 Send/Receive。[复现命令](TESTING.md#rust-networkdirect-transport) · [F5 存储互操作](INTEROP_F5.md)

## Windows 原生驱动与 Linux 对齐

| 工作项 | 环境与验收条件 |
| --- | --- |
| 跨机磁盘映射 | 准备独立 Windows 和 Linux 主机、兼容的 RDMA 网卡和专用测试命名空间。Windows 用 `nvmeofrdma.sys` 连接 Linux `nvmet-rdma`，记录 `Get-Disk` 的标识、容量和扇区大小。先核对 Linux 预置扇区，再由 Windows 写入、Flush、脱机，由 Linux 独立校验。最后验证 NTFS 挂载、目标重启及物理链路恢复后的磁盘标识、已刷盘文件和在途 I/O 结果。[原生驱动验收步骤](evidence/native-rdma-storport-2026-11-29.md) |
| 队列并发及故障恢复 | 先在软件 NDK 环境验证同一 I/O 队列上多条命令在途时的完成项匹配、超时、取消和重连，再扩展到多个 I/O 队列。验收测量实际在途深度，复核 512 B 与 4 KiB 扇区、跨 2 TiB 边界及换错命名空间时拒绝重连的行为。随后在同机双口复测，最后在两台物理主机上复测。[已有磁盘与恢复回归](TESTING.md#large-storport-namespace-and-recovery--大容量挂盘与重连) |
| 与 Linux 发起端对照 | 对同一 Linux 目标及后端，依次使用 Windows 和 Linux 发起端。固定链路速率、块大小、读写模式、队列深度、预热和刷盘策略。先取深度 1 的延迟基线，再测深度 4、16、32 的 4 KiB 随机和大块顺序 I/O。逐组记录 IOPS、带宽、p50/p99、CPU、实际队列深度和数据校验，公布 Windows/Linux 比值及尚存差距。 |
| Windows 对 Windows 与 USB4 | 第二台带 RDMA 网卡的 Windows 主机到位后，用原生驱动连接远端 F5，重复挂盘、写入和恢复测试。两台具备兼容 USB4 提供程序的主机到位后，先用 Rust 探测两端能力，再采集双边收发数据。单边操作和磁盘映射分别验证。[USB4 提供程序约束](TESTING.md#rust-networkdirect-transport) |

多命名空间、ANA/多路径和持久保留留到单路径挂盘、并发和恢复有可重复基线后再排期。当前可先推进 F5 目标队列以及软件 NDK 并发回归。跨机验收随对应设备就绪启动。
