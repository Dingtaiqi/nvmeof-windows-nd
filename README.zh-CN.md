# Windows 上的 NVMe over Fabrics

[English](README.md)

这个项目可以把通过 TCP 或 RDMA 导出的 NVMe 命名空间映射为 Windows 磁盘。两个原生 x64 发起端都是 StorPort 微型端口驱动。命名空间出现在 `Get-Disk` 后，Windows 就可以挂载已有分区并分配盘符。项目还提供用户态 NetworkDirect 程序 **F5**，既能作为发起端，也能把 Windows 上的普通文件导出为命名空间。

## 哪些场景已经验证？

| 发起端与目标端 | 实测结果 |
|---|---|
| **Windows StorPort → Linux `nvmet-tcp`**（`nvmeofnd2.sys`） | Windows Server 2025 映射了 2 TiB + 32 MiB 的命名空间。Windows 和 Linux 分别从 2 TiB 以上的分区读出同一份 NTFS 文件，校验一致。重启后恢复了原盘符。[Linux 目标与即插即用测试](evidence/windows-kernel-parity-2026-11-29.md) |
| **Windows StorPort → Windows F5，物理 RDMA**（`nvmeofrdma.sys` 0.1.0.3） | 在 Windows 11 工作站上，用线缆直连同一块 ConnectX-3 Pro 的两个端口。Windows 映射了 80 MiB 文件盘，完成 128 KiB 强制单元访问（FUA）写入、Flush 和 GPT/NTFS 挂载。将盘脱机、重启 F5 后，驱动自动重连。从目标镜像独立提取的 NTFS 文件与 Windows 读回的文件校验一致。[真机拓扑与校验值](evidence/native-rdma-connectx3-2026-11-29.md) |
| **Windows StorPort → 另一台 Windows，软件测试传输** | 客机在另一台 Windows 导出的 F5 文件盘上挂载了位于 2 TiB 以上的 NTFS 分区。换成相同容量的另一份镜像时，驱动拒绝连接。恢复原镜像后，盘符和文件校验值均恢复。[双机测试](evidence/windows-to-windows-rdma-2026-11-29.md) |
| **Windows 用户态 F5 ↔ Linux RDMA** | Windows 发起端可读写 Linux `nvmet-rdma`，Linux 发起端也可访问 Windows F5 目标。通过 iSCSI 桥，Windows 还曾以只读方式挂载一块 1 TB 的 Linux 磁盘。[F5 互操作手册](INTEROP_F5.md) · [1 TB 实盘记录](EVIDENCE-1TB.md) |

**Windows 原生内核驱动通过物理 RDMA 直挂另一台 Linux 主机仍待验证。** 共用的主机协议代码已通过 Soft-RoCE 与 Linux 交换数据。当前 Windows 原生 RDMA 驱动每个适配器配置一个命名空间，在一条 I/O 队列上逐条执行命令。ConnectX-3 Pro 的 40 Gb/s 是端口协商速率。原生 RDMA 吞吐量、与 Linux 的延迟差距以及拔线后的恢复仍待实测。[原生驱动实现与验证范围](evidence/native-rdma-storport-2026-11-29.md)

## 编译和测试

在装有 Visual Studio C++ 工具的 x64 Windows 上，从仓库根目录运行以下 PowerShell 命令。将 `ND_VS_DIR` 改为自己的 Visual Studio 安装目录。内核驱动还需要 Windows SDK 和 WDK，实测版本为 10.0.26100.0。

```powershell
$env:ND_VS_DIR = 'C:\Program Files\Microsoft Visual Studio\2022\Community'

.\src\run_wire.ps1 -Suite tcp
.\src\run_wire.ps1 -Suite ndk
.\src\driver\build_d2.cmd --unsigned --optimized
.\src\driver\build_d2.cmd --rdma-native --unsigned --optimized
```

TCP 构建将 `nvmeofnd2.sys` 写入 `src\driver\sym\d2`，RDMA 构建将 `nvmeofrdma.sys` 写入 `src\driver\sym\rdma`。安装前需生成驱动目录文件（CAT），并使用测试机信任的测试证书签名。测试机需启用 Windows 测试签名。也可以手动运行 GitHub Actions 工作流，勾选 `build_nvmetcp` 生成未签名的 x64 构建产物。[打包脚本](tools/package_nvmetcp_test.ps1) · [CI 工作流](.github/workflows/ci.yml)

编译 F5 时，解压微软 NetworkDirect 2.0.1 SDK，并指定包含 `include` 和 `lib\x64` 的目录。以下测试分别覆盖模拟连接和使用临时镜像的文件目标端，后者需要 Python 3。[NetworkDirect SDK](https://www.nuget.org/packages/NetworkDirect/2.0.1)

```powershell
.\src\run_f5.ps1 -BuildOnly -NetworkDirectSdk 'C:\sdk\NetworkDirect'
.\src\f5_interop.exe -simconnect
python tests/ndk/test_windows_peer.py src/f5_interop.exe
```

## 将命名空间映射为 Windows 磁盘

| 传输方式 | 发起端配置 | 首次安装 |
|---|---|---|
| TCP | 使用 `tools\set_nvmetcp_target.ps1` 配置 Linux 目标端的 IPv4 地址、端口、子系统 NQN 和固定的主机 UUID。标准 TCP 发起端使用 NSID 1。 | `devcon.exe install .\nvmeofndi2.inf 'root\nvmeofndi2'` |
| RDMA | 在上述参数之外，用 `-RdmaLocalAddress` 指定发起端 RDMA 网卡地址，用 `-NamespaceId` 选择命名空间。发起端需要可用的内核 NDK 提供程序，Windows F5 目标端需要 NetworkDirect v2 提供程序。 | `devcon.exe install .\nvmeofrdma.inf 'root\nvmeofrdma'` |

在对应的已签名驱动包目录中，以管理员身份运行首次安装命令。**已有适配器应更新原设备**，重复运行首次安装命令会新建一个根设备实例。将磁盘联机前，用容量和 UniqueId 核对目标。有分区的命名空间可以直接挂载。格式化和写入测试应使用专用空镜像。普通 NTFS 卷只允许一台主机写入。[TCP 配置步骤](evidence/nvmetcp-perf-2026-11-28.md#repeat-the-comparison) · [Windows F5 目标端和 RDMA 发起端命令](evidence/windows-to-windows-rdma-2026-11-29.md#connecting-two-windows-hosts-with-physical-rdma-adapters)

适配器安装后，用以下命令列出 Windows 磁盘，按容量和标识符核对导出的命名空间。

```powershell
Get-Disk | Select-Object Number, FriendlyName, UniqueId, Size, OperationalStatus
```

**旧版 TCP 回环盘升级。** 1.0.3.1 修复了工作线程统计耗时时的除零故障，也避免了重复的旧式适配器两次暴露同一卷。从 1.0.0.0 升级的实测顺序是先将映射盘脱机、停止本地目标，再正常重启。原 NTFS 卷恢复后，已有文件的校验值与升级前备份一致。[升级与关机测试记录](evidence/windows-tcp-upgrade-2026-11-29.md)

## 用户态工具与性能数据

- **iSCSI 桥。** F5 可以把在线的 RDMA 命名空间提供给 Windows 自带的 iSCSI 发起端。桥服务默认只读，持久 iSCSI 会话可用于服务重启后的重连。[安装服务](src/install.ps1) · [卸载](src/uninstall.ps1) · [实盘记录](EVIDENCE-1TB.md)
- **VHD 挂载。** 把命名空间下载为本地镜像，挂载为固定大小的 VHD，在卸载时将修改写回目标并执行 Flush。[挂载脚本与示例](src/mount_nvmeof.ps1)
- **TCP 性能基线。** 在已记录的 VirtIO 单连接对照测试中，使用 1 MiB 顺序 I/O、队列深度 32 时，Windows 读写分别达到 1,910 和 1,415 MiB/s，同一目标上的 Linux 分别为 2,367 和 1,591 MiB/s。报告列出了对应代码版本、4 KiB 测试结果、延迟分位数和 fio 参数。[TCP 性能报告](evidence/nvmetcp-perf-2026-11-28.md)

## 更多文档

- 在虚拟机中用内存盘复现 StorPort 文件系统和错误恢复测试。[模拟器测试步骤](evidence/rdma-storport-sim.md)
- 查找协议设计、硬件测量和早期驱动开发记录。[设计记录](DESIGN.md) · [内核驱动开发记录](KERNEL-NVMEOF-STATUS.md) · [10 月路线图](ROADMAP.md)

## 许可证

项目代码采用 Apache-2.0。第三方材料适用各自的许可证。[许可证正文](LICENSE) · [版权声明](NOTICE) · [第三方材料](THIRD-PARTY.md) · [商业使用说明](COMMERCIAL.md)
