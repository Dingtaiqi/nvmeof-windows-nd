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

## 易失写缓存与部分完成

在更新后的模拟器中，48 MiB 命名空间使用两个内存映像，分别保存当前可读的数据和模拟介质已提交的数据。模拟掉电会恢复已提交的数据，重新启动 Windows 会重建两个映像。普通链路断开时两个映像均保留。每个发生过普通写入的 4 KiB 页只加入一次脏页列表，Flush 只复制列表内的页。FUA 按命令覆盖的逻辑扇区提交，边界上的其他扇区继续遵循原有的缓存状态。读 FUA 的处理依据 NVM 命令集的 Read 定义。[NVM Express 1.4c](https://nvmexpress.org/wp-content/uploads/NVM-Express-1_4c-2021.06.28-Ratified.pdf)

在 Windows Server 2025（26100）上，安装后和重启后各运行了一轮。测试分别核对了初始内容、故障前的新内容和恢复后的预期内容。

| 检查 | 观察结果 |
|---|---|
| 普通断链和模拟掉电 | 断链后未刷新的内容仍可读。掉电恢复了 3 个脏页，未提交扇区回到基线内容 |
| 同页的 FUA 与普通写 | LBA 260 的 FUA 写和 LBA 262 的 FUA 读覆盖的数据均保留，相邻普通写按预期回滚 |
| 显式 Flush | 恢复后重新写入并 Flush，再模拟掉电，脏页数为 0，写入内容保留 |
| 正常文件刷新 | 在 NTFS 文件上调用 FileStream.Flush(true)，两轮的目标 Flush 计数均从 13 增至 14 |
| 分块 I/O 出错 | 12 KiB 读和写被拆为三个 4 KiB 命令。第二个命令出错时，在 StorPort 通知处记录的完成长度均为 4,096 字节。独立读回显示仅写入前缀改变。断链时新请求的完成长度为 0 |
| 文件系统回归 | 两轮中，重连后的 12 MiB 校验文件均通过 3,072 块 CRC32C 和整个文件的 SHA-256 校验 |
| 排队写入和间隔刷新 | fio 3.41 以 windowsaio、direct=1、QD8 写入 2,048 个 4 KiB 块，每 32 块刷新并在结束时再刷新。fio 记录了 63 次周期同步，目标 Flush 计数增加 64。直接读回的 2,048 块全部通过校验 |

上述缓存模式页由模拟构建提供。普通 TCP 构建也编译通过。部分完成长度的修正在共享 StorPort 路径上，运行时验证使用模拟构建。当前版本的已测签名 SYS 的 SHA-256 为 `1FE40DB420EBCBE62713FEAE4A840FB9171C2C6453BC1D6A516E116C2D2B93F7`。测试机没有 RDMA 适配器。

## 复现

在装有 x64 MSVC 和 WDK 10.0.26100.0 的 Windows 编译机上运行以下命令。

```cmd
src\driver\build_d2.cmd --rdma-sim --unsigned --optimized
```

使用测试证书签署生成的 `nvmeofrdsim.sys`，配套 INF 为 `src/driver/nvmeofrdsim.inf`。在隔离的测试签名客机中安装包含 SYS、INF 和已签名 CAT 的包，以 DevCon 为 `ROOT\NVMEOFRDSIM` 创建一个根设备。以管理员运行以下命令，选择空闲盘符及新的结果目录。脚本只接受序列号、容量和扇区大小匹配的全新 RAW 模拟盘。

```powershell
.\tools\test_rdma_storport_sim.ps1 -InitializeTestDisk -DriveLetter R -ResultDirectory C:\Lab\rdma-sim-results
```

脚本先在空白模拟盘上核对扇区内容，然后运行 fio 的 windowsaio 直接 I/O 测试，同时检查 Win32 文件刷新与显式 SCSI Flush。测试开关 `LinkDown` 位于测试服务自身的 `Parameters` 注册表子项。默认构建仍生成 NVMe/TCP 驱动，两种构建使用独立的服务和硬件 ID。

旧版测试（提交 6b5fda4）的签名 SYS 的 SHA-256 为 `592C387182D805BBD4C4E27F1088F5DB24B1FACFCF1309A58729A4A23F8CD112`。
