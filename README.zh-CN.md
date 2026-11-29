# Windows 上的 NVMe over Fabrics（NVMe-oF）

[English](README.md) · [测试记录](TESTING.md#中文实测记录) · [开发路线](ROADMAP.md)

这个项目让 Windows 把远端导出的 NVMe 命名空间当作磁盘使用。它提供 **NVMe/TCP** 和 **NVMe/RDMA** 两个原生 x64 StorPort 驱动。连接后，可以在“磁盘管理”或 `Get-Disk` 中找到这块盘，将它联机、挂载已有分区并分配盘符。

Windows 也可以充当存储目标端。项目自带的用户态程序 **F5** 使用 Microsoft NetworkDirect，可以把 Windows 上的普通文件导出为 NVMe/RDMA 命名空间。反过来，F5 也能连接 Linux 的 `nvmet-rdma` 目标，或通过 iSCSI 桥让 Windows 自带的 iSCSI 发起端挂载远端存储。

## 选择连接方式

| 你想做什么 | 使用哪个组件 |
| --- | --- |
| 在 Windows 挂载 Linux 导出的 NVMe/TCP 磁盘 | 用 `nvmeofnd2.sys` 连接 Linux 的 `nvmet-tcp` 目标，普通 IPv4 网络即可。 |
| 用 Windows 原生 RDMA 驱动映射磁盘 | 用 `nvmeofrdma.sys`，需要 RDMA 网卡及其内核 Network Direct 提供程序（NDKPI）。每个适配器可配置一个命名空间。原生驱动跨物理主机连接 Linux 仍待验证。 |
| 把 Windows 上的文件作为 RDMA 磁盘导出 | 用 F5 作为目标端，把普通文件作为命名空间的后端。网卡需要用户态 NetworkDirect v2 提供程序。[Windows 文件目标端配置](evidence/windows-to-windows-rdma-2026-11-29.md#connecting-two-windows-hosts-with-physical-rdma-adapters) |
| 用 Windows 自带的 iSCSI 发起端挂载 Linux RDMA 磁盘 | 在 Windows 上运行 F5 iSCSI 桥。它把本机的 iSCSI 请求转换为 NVMe/RDMA，服务默认只读。[Linux 互操作指南](INTEROP_F5.md) · [桥接服务安装脚本](src/install.ps1) |

## 编译 Windows 驱动

安装 Visual Studio C++ 工具、Windows SDK 和 x64 Windows 驱动程序工具包（WDK 10.0.26100.0）。在仓库根目录打开 PowerShell，将 Visual Studio 路径改为实际安装目录，按需运行 TCP 或 RDMA 的构建命令。

```powershell
$env:ND_VS_DIR = 'C:\Program Files\Microsoft Visual Studio\2022\Community'
.\src\driver\build_d2.cmd --unsigned --optimized
.\src\driver\build_d2.cmd --rdma-native --unsigned --optimized
```

TCP 产物是 `src\driver\sym\d2\nvmeofnd2.sys`，RDMA 产物是 `src\driver\sym\rdma\nvmeofrdma.sys`。安装前将所选驱动与 INF、CAT 一起打包，用测试机信任的证书签名，并在该机启用测试签名。[驱动打包脚本](tools/package_nvmetcp_test.ps1)

构建 F5 需要安装 x64 MSVC 版 Rust，并解压 NetworkDirect 2.0.1 SDK。运行 `.\src\run_f5.ps1 -BuildOnly -NetworkDirectSdk 'C:\sdk\NetworkDirect'`，将路径改为包含 `include` 和 `lib\x64` 的目录。STag 测试与 F3 到 F7 共用同一份 Rust 适配器查询。F5 的两个文件后端都会在分配内存前检查注册上限。[NetworkDirect SDK](https://www.nuget.org/packages/NetworkDirect/2.0.1)

## 探测 RDMA 网卡并测试链路

在 Windows 上使用 x64 MSVC 版 Rust 和上述 SDK 构建工具。探测结果按 NDv2 地址列出适配器 ID、注册内存上限、队列深度及网卡声明的读能力。

```powershell
cd rust/nd-transport
$env:NETWORKDIRECT_SDK = 'C:\sdk\NetworkDirect'
cargo build --release --locked
.\target\release\nd-transport.exe probe --json
```

同一个工具可以绑定两端的 IPv4 地址，测量 Send/Receive 的完整往返延迟和单向吞吐。单机双口用网线直连时，验收脚本会检查两个物理端口的 RDMA 收发计数。[运行示例与指标口径](TESTING.md#rust-networkdirect-transport)

## 挂载一个命名空间

1. 准备目标端的 IPv4 地址、端口和子系统 NQN，在配置脚本中填入这些参数和固定的主机 UUID。TCP 使用 NSID 1。RDMA 还需通过 `-RdmaLocalAddress` 指定本机网卡地址，通过 `-NamespaceId` 选择命名空间。[配置脚本](tools/set_nvmetcp_target.ps1)
2. 在对应的已签名驱动包目录中，以管理员身份安装适配器。如果系统已有该适配器，更新它绑定的驱动即可。[TCP 配置步骤](evidence/nvmetcp-perf-2026-11-28.md#repeat-the-comparison) · [RDMA 配置步骤](evidence/native-rdma-storport-2026-11-29.md#build-and-test-on-an-rnic) · [旧版 TCP 升级步骤](evidence/windows-tcp-upgrade-2026-11-29.md)
3. 运行 `Get-Disk | Select-Object Number, FriendlyName, UniqueId, Size, OperationalStatus`，按标识符和容量核对目标盘，再将其联机。已有文件系统可以直接挂载。格式化测试请使用专用空盘，普通 NTFS 卷同一时间只由一台主机写入。

## 项目文档

- [实测记录与性能对比](TESTING.md#中文实测记录)汇总了物理网卡、软件模拟和 Linux 互操作测试，并标明每种测试覆盖的范围。
- [本地 VHD 挂载脚本](src/mount_nvmeof.ps1)可以把命名空间复制为本地 VHD，在卸载时将修改写回。
- [设计记录](DESIGN.md)和[内核驱动开发记录](KERNEL-NVMEOF-STATUS.md)说明了实现过程。

项目代码采用 Apache-2.0 许可证。[许可证正文](LICENSE) · [版权声明](NOTICE) · [第三方材料](THIRD-PARTY.md) · [商业使用说明](COMMERCIAL.md)
