# Windows StorPort 的 NVMe/RDMA 模拟后端

Windows Server 2025 x64 测试客机通过项目的 StorPort miniport 枚举到 48 MiB 的磁盘。磁盘型号为 `NVMeoFND RDMA SIM LUN`，序列号为 `NVMEOFRDSIM00000001`，逻辑扇区为 512 字节。Windows 报告的总线类型为 Fibre Channel，这是 StorPort 的枚举结果。客机没有可用的 RDMA 适配器。

## 测试覆盖

测试构建复用了 StorPort 的 SRB 队列、工作线程、Identify 解析、命令分批、SCSI 完成和控制器重连。模拟后端在内核中处理 64 字节 NVMe 命令、带地址和密钥的 SGL 以及 16 字节完成项。它用同步内存复制执行数据传输，RAM 命名空间的寿命为一次驱动加载。真实 NDK 队列、异步完成、RNIC 和跨机传输需单独验证。

2026-11-28 在首次安装和客机重启后各执行了一轮测试。重启时 Windows 自动启动设备，PnP 问题码为 0，无须重新启用设备。重启产生了一块新的 RAW 盘，两轮分别初始化自己的卷。

| 操作 | 两轮各自的结果 |
|---|---|
| 将模拟盘格式化为 NTFS 并挂载 R 盘 | 成功 |
| fio 直接写入带偏移和 CRC32C 的 12 MiB 文件 | 3,072 个 4 KiB 块 |
| 显式发送 SCSI SYNCHRONIZE CACHE | GOOD，目标 Flush 计数增加 1 |
| 模拟链路断开后直接读、写 | 两个请求均返回错误，传输 0 字节 |
| 模拟链路断开后发送 SYNCHRONIZE CACHE | CHECK CONDITION，后端成功 Flush 计数不变 |
| 恢复链路并重新建立控制器 | 原卷标识相同，3,072 个块验证通过，文件 SHA-256 与断链前一致 |

另在 4 KiB、QD8、读写比例设为 70/30 的随机负载运行中断链。fio 报告 209,101 次读和 89,890 次写，设置断链到 fio 报错退出用时 587 ms。恢复后，控制器重建一次，另一份校验文件的全部 3,072 个块读回成功。该时间包括测试开关轮询、Windows I/O 与 fio 退出，不是命令延迟或硬件故障检测指标。

## 复现

在装有 x64 MSVC 和 WDK 10.0.26100.0 的 Windows 编译机上运行以下命令。

```cmd
src\driver\build_d2.cmd --rdma-sim --unsigned --optimized
```

使用测试证书签署生成的 `nvmeofrdsim.sys`，配套 INF 为 `src/driver/nvmeofrdsim.inf`。在隔离的测试签名客机中安装包含 SYS、INF 和已签名 CAT 的包，以 DevCon 为 `ROOT\NVMEOFRDSIM` 创建一个根设备。以管理员运行以下命令，选择空闲盘符及新的结果目录。脚本只接受序列号、容量和扇区大小匹配的全新 RAW 模拟盘。

```powershell
.\tools\test_rdma_storport_sim.ps1 -InitializeTestDisk -DriveLetter R -ResultDirectory C:\Lab\rdma-sim-results
```

脚本使用 fio 的 windowsaio 引擎和直接 I/O，通过显式 SCSI 命令检查 Flush。卷级刷新在此配置下可能被 Windows 合并或省略。测试开关 `LinkDown` 位于测试服务自身的 `Parameters` 注册表子项。默认构建仍生成 NVMe/TCP 驱动，两种构建使用独立的服务和硬件 ID。

本轮验证的测试签名 SYS 的 SHA-256 为 `592C387182D805BBD4C4E27F1088F5DB24B1FACFCF1309A58729A4A23F8CD112`。
