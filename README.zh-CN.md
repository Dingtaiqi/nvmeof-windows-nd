# Windows 上的 NVMe over Fabrics

**中文** | [English](README.md)

本项目提供 Windows 的 NVMe/TCP StorPort 发起端，以及基于 NetworkDirect 的用户态 NVMe/RDMA 发起端和目标端。实验版原生 NVMe/RDMA 驱动通过 Windows NDKPI 将指定命名空间接入 StorPort。

## 传输与磁盘支持

| Windows 访问路径 | 已验证的能力 |
|---|---|
| NVMe/TCP · 原生 StorPort 微型端口（`nvmeofnd2.sys`） | Windows Server 2025 映射了 Linux 导出的 2 TiB + 32 MiB 命名空间，重启后自动恢复 NTFS 盘符。Windows 和 Linux 分别读取了位于 2 TiB 以上分区的同一文件，校验一致。测试还覆盖目标延迟上线和 6 次适配器停用、启用。[内核验证记录](evidence/windows-kernel-parity-2026-11-29.md) · [1.0.3.1 真机升级与原盘校验](evidence/windows-tcp-upgrade-2026-11-29.md) |
| NVMe/RDMA · 原生 StorPort 微型端口（`nvmeofrdma.sys`） | 在 ConnectX-3 Pro 双口物理回环上，Windows 已映射 F5 导出的 80 MiB 磁盘，通过 128 KiB FUA 写入、Flush 和读回校验。共用的主机协议代码也通过 Soft-RoCE 与 Linux nvmet-rdma 实际读写。Windows 物理直连 Linux 的整链路待验。[原生驱动真机记录](evidence/native-rdma-connectx3-2026-11-29.md) · [构建、实测与真机步骤](evidence/native-rdma-storport-2026-11-29.md) |
| Windows → Windows · 原生 StorPort 接入 F5 目标端 | Windows Server 2025 在另一台 Windows 导出的文件盘上挂载了位于 2 TiB 以上的 NTFS 分区。通过软件 NDK 提供程序验证了 FUA、目标端独立校验和重连时的磁盘身份检查。单卡双口物理回环上已挂载 NTFS。重启 F5 后，Windows 自动找回了同一块盘，原文件校验一致。跨主机物理直连仍待实测。[双机结果和连接步骤](evidence/windows-to-windows-rdma-2026-11-29.md) |
| NVMe/RDMA · 用户态 NetworkDirect（F5） | 有与 Linux 对端双向互操作的硬件测试记录。Windows 上的两端 F5 经 ConnectX‑3 Pro 双口物理回环完成了 64 MiB 文件写入、Flush 和独立读回校验。[网卡计数和校验值](evidence/connectx3-windows-loopback-2026-11-29.txt)通过 iSCSI 桥，Windows 自带的 iSCSI 发起端曾将一块 1 TB Linux SSD 以只读方式挂载。[互操作手册](INTEROP_F5.md) · [实盘记录](EVIDENCE-1TB.md) |
| NVMe/RDMA · StorPort 模拟驱动（`nvmeofrdsim.sys`） | Windows Server 2025 客机挂载了 48 MiB 内存盘，验证了 NTFS 读写、Flush、FUA、部分完成和模拟故障恢复。目标端位于客机内核内存中。原生 StorPort 经 RDMA 网卡访问远端 Linux 命名空间仍待验证。[测试步骤与结果](evidence/rdma-storport-sim.md) |

TCP 性能记录给出了同一实验拓扑下 Windows 和 Linux 的分项结果。Windows 原生内核 RDMA 到 Linux 的吞吐与延迟尚无实测值。本文记录项目测试结果，项目未声称获得微软驱动认证或 NVM Express 规范符合性认证。[TCP 测试条件与结果](evidence/nvmetcp-perf-2026-11-28.md)

## 目录

| 路径 | 是什么 |
|---|---|
| `src/nvmeof_wire.h` | 线上格式：capsule/CQE/SGL/Identify/状态码，每个布局都有 `NVMEOF_STATIC_ASSERT` 钉住 |
| `src/nvmeof_rdma.h` | 传输层：`Device` / `Queue` / `acceptChecked()`（按 Linux 的规则校验 Connect 私有数据） |
| `src/f1_bringup.cpp` | F1 连接与 Identify |
| `src/f3_io.cpp` | F3 读写正确性 + 错误路径（含 0x4f invalidate 子类型） |
| `src/f4_pipeline.cpp` | F4 流水线吞吐（8 条在飞） |
| `src/f5_interop.cpp` | **F5 互操作**：`-initiator` 打任意对端，`-target` 给真实 host 用（32 槽 receive ring，覆盖它宣称的窗口） |
| `src/f6_lifecycle.cpp` | F6 host 完整序列 + 目标侧生命周期（31 条断言） |
| `src/f7_faults.cpp` | F7 故障注入（对端消失、反向消失） |
| `src/nvmeof_auth.h` | DH-HMAC-CHAP 的密码学原语：CNG 的 SHA/HMAC + 自研定长 Montgomery 模幂（`nvmeof_bignum.h`）+ RFC 7919 ffdhe 群（`nvmeof_dhgroups.h`） |
| `src/nvmeof_dhchap.h` | DH-HMAC-CHAP 协议：密钥解析（DHHC-1 + CRC32）、`Kt` 变换、target 半边、host 半边、环回自检 |
| `src/wire_selftest.c` | 字节级 golden 自检，C 与 C++ 双份编译 |
| `src/xref_constants.py` | 常量与两份 Linux 参考头文件**逐值比对**（104 对，含 DH-HMAC-CHAP 的 21 个）；这个数字就是脚本自己打印的那个，随着 target 通告的能力增加而增长 |
| `src/run_all.ps1` | 一次跑完全部 14 套并给结论表（约 220 秒） |
| `src/interop_link.ps1` | 互操作链路：桥接 + 搬 IP/路由 + 降 MTU，失败自动回滚 |
| `src/f5_session.ps1` | **互操作整场**：链路 → 对端 → 方向 A → discovery → 方向 B → 一份报告文件；`-Auth` 换成带认证的版本 |
| `src/run_f5_auth.ps1` | DH-HMAC-CHAP 六个用例（本机两口直连，不需要 Linux） |
| `src/nvmeof_config.h`、`src/bridge.conf.example` | 桥的配置文件：一行一个命令行 token（不带前导横线），支持注释与行尾注释。**文件提供选项，命令行提供模式与它的位置参数地址**，命令行给了的开关优先。`-checkconfig <path>` 校验文件并退出，什么都不打开 |
| `src/run_fuzz.ps1` | iSCSI wire fuzzer，**编两遍跑两遍**：一遍在 AddressSanitizer 下做 20 万次变异（PDU 构造器、login 文本、协商助手，以及按操作序列驱动的挂起写表），另一遍故意读堆缓冲区后一字节、**要求** ASAN 抓住；抓不到就判套件失败，因为"不会失败的 fuzzer"和"根本没在看"长得一模一样。它第一次跑就抓到真 bug：畸形报价 `"12abc"` 让数字键协商返回 12 字节，而 RFC 7143 §13.14 的下限是 512（DESIGN §8.75） |
| `src/run_iscsi.ps1` | iSCSI 层自己的测试，**不需要硬件也不需要网卡**：4 字节 padding、BHS 取值器、每个 PDU 构造器对精确字节、login 文本解析、协商规则（InitialR2T 取 OR、ImmediateData 取 AND、数字键取小值）、保护后端 staging 缓冲的 R2T burst 尺寸、挂起写表。`-AllToolsets` 用机器上每个 MSVC 工具集各编一遍 |
| `src/hygiene.ps1` | 检查 SPDX 文件头、PowerShell 文件编码和文档编码，本地测试与手动触发的 CI 共用此脚本。 |
| `src/tune_initiator.ps1` | 读 / 应用 / 还原 Windows iSCSI initiator 的调优（`MaxTransferLength` / `MaxBurstLength` / `MaxRecvDataSegmentLength`），并用**真正有效**的方式重载驱动。`-Show` / `-Apply` / `-Restore` |
| `src/nvmeof_iscsi.h`、`src/nvmeof_iscsi_pending.h` | **用户态 iSCSI target**：三段式 login、SendTargets、NOP/Logout/TaskMgmt、SCSI 命令集（INQUIRY/VPD、MODE SENSE、READ CAPACITY、REPORT LUNS、READ/WRITE(10/16) 走 R2T、SYNCHRONIZE CACHE）。每连接一个对象一个线程，backend（一条队列对）用互斥量串行。装不进命令 PDU 的写按 ITT 挂起成状态（`PendingWrite`，窗口 8），不是在 `handleScsi()` 里阻塞等 Data-Out；挂起表有三条规则：**一个 ITT 一条**（重复的回 CHECK CONDITION `0x0B/0x00`）、**表按命令窗口有界**（超了回 `0x04/0x44`）、**60 s 没有任何 Data-Out 就结束会话**——比 initiator 自己的 60 s request hold 加 15 s SRB 超时更长，所以只会打在真的消失了的对端上（DESIGN §8.72） |
| `src/tools_bridge_status.ps1` | 读正在运行的桥写出的状态文件（`-statusfile`，`install.ps1` 默认已传），并给出监控友好的退出码：0 新鲜、2 缺文件、**3 陈旧**（文件停止更新 —— 进程死了或卡住了，提示里说清怎么区分）、4 不可解析。它存在的原因就是桥自己的日志在服务运行时被占用读不了 |
| `src/tools_iscsi_write.ps1` | 写路径端到端逐字节检查：确定性图案写入 → initiator 读回 → 自建 SCSI pass-through 发 SYNCHRONIZE CACHE → 比对后端 namespace 文件（三条独立证据） |
| `src/tools_iscsi_perf.ps1` | 经 Windows 自带 initiator 量桥吞吐：自己起后端与桥、登录、按块大小扫 QD1 与 N 个并发读者，并打印桥自己的每条命令耗时分解 |
| `src/tools_nd_bw.ps1` | 纯链路基线：驱动官方 NetworkDirect `nd_write_bw` / `nd_read_bw` / `nd_send_bw` / `nd_*_lat` 扫消息尺寸，并按数据行解析（各版本列顺序不同，按 "Gb/s" 关键字抓会抓到表头） |
| `src/tools_login_probe.ps1` | 把 Windows 真实发出的 iSCSI login **逐字节重放**给任意 target（做 LIO 参考实现的 A/B 对比用） |
| `src/mount_nvmeof.ps1` | 命名空间 → fixed VHD → 盘符，卸载时回推 |
| `EVIDENCE-1TB.md` | 1 TB 真盘挂到 Windows 的全部实测输出（含拆除记录） |
| `ROADMAP.md` | **还差什么才算完备**，写成可排期的工作表：每项的范围、依赖、工作量估算，以及——每一项都有——验收判据；另有里程碑、关键路径，和会改变排序的几个决定 |
| `ref/linux_nvme.h`、`ref/linux_nvme_rdma.h` | 参考副本，供上面对比与查证 |
| `linux/` | 对端脚本：`nvmet_setup.sh`（含 rxe 软件 RoCE 与可选 `AUTH_KEY=` 认证）、`f5_linux_up.sh`、`nvmet_teardown.sh`、`f5_dirb_check.sh`（方向 B）、`f5_dirb_auth.sh`（方向 B + 认证）、`f5_dirb_demo.sh`（宽扫描 + 持久化演示）、`f5_nvmet_ref*.sh`（把 nvmet 当规格逐行量参考答案）、`f5_dsm_check.sh`（DSM 的 AD 位到底在哪） |

## 用户态 RDMA 编译环境

1. **Visual Studio**（含 C++ 桌面工作负载，用它的 `VsDevCmd.bat` 提供 `cl.exe`）。
2. 微软的 NetworkDirect 包提供 `ndspi.h`、`ndsupport.h` 和 x64 的 `ndutil.lib`。
   解压后，在仓库根目录执行下面的命令，传入实际解压目录。F5 编译脚本会通过
   `vswhere` 查找 Visual Studio。连接远端 RDMA 目标还需要提供程序报告可用的本机地址。
   [微软 NetworkDirect 2.0.1 下载页](https://www.nuget.org/packages/NetworkDirect/2.0.1)

   ```powershell
   .\src\run_f5.ps1 -BuildOnly -NetworkDirectSdk 'C:\sdk\NetworkDirect'
   ```
3. 三个路径通过**环境变量**覆盖，不设就用本机实测的默认值，**不需要改脚本**：

   | 环境变量 | 含义 | 不设时的默认值 |
   |---|---|---|
   | `ND_VS_DIR` | Visual Studio 安装目录 | `F:\Microsoft Visual Studio\18\Community` |
   | `ND_NDUTIL_INC` | NetworkDirect 头文件目录 | `D:\rdma\NetworkDirect\src\ndutil` |
   | `ND_NDUTIL_LIB` | `ndutil.lib` 所在目录 | `D:\rdma\NetworkDirect\src\x64\Release` |
   | `ND_MLNX_INC` | 厂商 NDv2 头目录（可选） | `C:\Program Files\Mellanox\MLNX_VPI\IB\SDK\inc\ndv2` |

   脚本自己所在目录一律用 `$PSScriptRoot` 推导，所以仓库放在哪里都能跑：

   ```powershell
   $env:ND_VS_DIR     = 'C:\Program Files\Microsoft Visual Studio\2022\Community'
   $env:ND_NDUTIL_INC = 'C:\ndsdk\src\ndutil'
   $env:ND_NDUTIL_LIB = 'C:\ndsdk\src\x64\Release'
   cd <仓库>\src ; .\run_wire.ps1        # 先跑这个：不需要网卡
   ```

4. `ref/` 下两份是 Linux 内核的参考头文件（`linux_nvme.h` / `linux_nvme_rdma.h`，
   GPL-2.0 的 UAPI/内核头），**只作对照阅读，不参与编译**。

## 跑起来

执行 `src\f5_interop.exe -simconnect` 可在 Windows 本机运行模拟连接测试。它在进程内模拟
NetworkDirect 连接器、队列对和完成队列，NVMe 命令由 F5 的发起端提交、由目标端处理。
测试连接管理队列和 I/O 队列，识别内存盘，写入 64 KiB，执行 Flush 并校验读回数据，
再新建会话读回同一段数据。退出码 0 表示通过。Windows 提供程序兼容性和链路性能需要另行实测。

在装有可用 NetworkDirect 提供程序且具备两个已连接 RDMA 端口的机器上，可运行全部 14 套测试。

```powershell
cd <仓库>\src
.\run_all.ps1
```

单独跑某一套：`run_xref.ps1`、`run_wire.ps1`、`run_auth.ps1`、`run_f1.ps1`、`run_f3.ps1`、
`run_f4.ps1`、`run_f5.ps1`、`run_f5_auth.ps1`、`run_iscsi.ps1`、`run_f6.ps1`、`run_f7.ps1`、
`run_stag.ps1`。

`run_xref.ps1`、`run_wire.ps1`、`run_auth.ps1`、`run_iscsi.ps1` 和 `run_fuzz.ps1` 不需要网卡也不需要
NetworkDirect SDK。手动触发的 CI 会运行这五套、TCP 报文测试和 `hygiene.ps1`。
`run_iscsi.ps1` 把 iSCSI 层按同样方式钉住：没有 target、没有 initiator、
没有 RDMA，直接驱动 PDU 构造器、login 文本、协商规则与挂起写表。
`run_fuzz.ps1` 把 wire fuzzer **编两遍**：一遍在 AddressSanitizer 下跑 20 万次变异，另一遍故意越界读
一个字节、**要求** sanitizer 抓住它 —— 那一遍如果通过，套件判失败，因为"找不到东西的 fuzzer"和
"根本没在看"的 fuzzer 长得一模一样。

每套的规则都一样：**删掉旧 exe → 看编译退出码 → 比对源码与头文件时间戳**，
绝不运行"看起来还在"的旧二进制（这条是从一次真实事故里来的，见 DESIGN §8.6）。

## 与远端主机互操作的用户态 RDMA 程序

| 场景 | 用什么 |
|---|---|
| Linux `nvme-cli` / 任何外来 host 打我们 | **`f5_interop.exe -target <ip> <port>`** |
| 我们的 host 打 Linux `nvmet` 或任何对端 | `f5_interop.exe -initiator <serverIp> <port> <localIp> [-subnqn <nqn>]` |
| 自测（两端都是我们） | 任意 `run_f*.ps1` |

**F6 的 target 是生命周期测试替身，不是互操作 target**：它的 host 是严格一问一答，
所以它只挂一个 Receive，遇到会流水的真实 host 会丢 capsule（DESIGN §8.41）。
F5 的 target 有 32 槽 receive ring 与延迟完成，能扛住队列深度 32 的 host。

## 用户态 RDMA 互操作结果

下表记录 F 系列 NetworkDirect 测试与 iSCSI 桥测试。1 TB 磁盘和各项吞吐数字对应表中各自的访问路径。[设计与测量记录](DESIGN.md)

| 验收项 | 状态 |
|---|---|
| 1 wire 自检 | ✅ `run_wire.ps1` |
| 2 两端 Identify 一致 | ✅ F1 / F6 |
| 3 写后读逐字节一致 | ✅ F3 |
| 4 错误路径有界（含对端消失，双向） | ✅ F3 / F6 / F7 |
| 5 **我们的 host ↔ Linux `nvmet`** | ✅ **跑通了**：`initiator failures: 0`（36 项检查），含逐字节一致的 WRITE/READ、32 条在飞的流水线，以及 **4 条 I/O 队列各自同时跑一条命令**（DESIGN §8.46、§8.49） |
| 6 用户态 RDMA 写吞吐 | F4 使用同一台 Windows 主机上两个直连的 40 Gb/s 端口，单 I/O 队列、8 条命令在途。1 MiB 写入三次分别为 **1,722 / 1,552 / 1,531 MiB/s**。256 KiB 写入均值为 **1,508 MiB/s**。在相同端口上，NetworkDirect 工具的 256 KiB 裸写入为 2.97 GB/s（DESIGN §8.67）。 |
| 7 **我们的 target ↔ Linux `nvme-cli`** | ✅ **跑通了**：`nvme connect` rc=0，`nvme list` 出现 `NDVMEOF0000000000001`，128 块写入→flush→读回 **`cmp` 逐字节相同**；主机建 **8 条 I/O 队列**、命令分散在 **6 条**上（DESIGN §8.46、§8.49） |
| 8 **DH-HMAC-CHAP 在带内认证** | ✅ **两个方向都跑通了（Linux 对端实测）**：真 Linux 主机用 `nvme connect -S <key>` 认证到我们的 target（内核日志 `qid 0: authenticated with hash hmac(sha256) dhgroup ffdhe2048`，单向与**双向**都通过并搬运了数据，**错密钥被拒**，`authRefused=0`）；反向也一样——我们的 host 认证到**要求认证的 nvmet**，`Success2 sent (the controller's own response verified)`，即真 ffdhe2048 DH + 双向（DESIGN §8.51、§8.52） |
| 9 **Linux 的 1 TB 真盘成为 Windows 的活动盘** | ✅ Linux `/dev/nvme1n1`（CT1000P3PSSD8，1953525168 × 512 B = 931.51 GiB）出现为 `Get-Disk` #3，**Online**、GPT、NTFS `E:` 可读；两次与 Linux 侧的字节级对照；**全程零写入**（DESIGN §8.55、§8.56，[EVIDENCE-1TB.md](EVIDENCE-1TB.md)） |
| 10 iSCSI 桥持续读写 | 64 KiB 读取在单个同步读取线程下为 **79 MB/s**，8 个读取线程合计 **230.6 MB/s**。在 48 MiB 测试命名空间上调整 iSCSI 突发尺寸后，QD1 下 4 MiB 读取为 **75–82 MB/s**，写入 16 MiB 用时 **275 ms**，读回数据逐字节一致（DESIGN §8.59、§8.68）。 |

第 5、7 项是唯一能发现"我们两端一起写错"的测试——第一次真跑，
它们一共抓出 **11 个缺陷**，其中 7 个是我们两端对同一字段的理解与规范不一致，
而此前 8/8 自检全绿（DESIGN §8.46）。**自检证明内部一致，不证明正确。**

**这两项现在是一条命令**（实测：双向都过，之后 `run_all.ps1` 9/9、137 秒）：

```powershell
.\f5_session.ps1 -LaptopIp <对端> -LaptopUser <用户>        # 链路 → 对端 → 方向 A → discovery → 方向 B
.\f5_session.ps1 -Auth -LaptopIp <对端> -LaptopUser <用户>  # 同一条链路，方向 B 带 DH-HMAC-CHAP
.\f5_session.ps1 -Down                                      # 拆桥 + 回读验证
```

原始输出落在 `src/f5_session_<时间戳>.txt`。把手工步骤固化成脚本的过程里
**又抓出 4 个缺陷**（方向 A 漏传本地 IP、探测对端地址的时机反了、
远程命令串穿过 PowerShell→ssh→bash 会丢引号、方向 B 脚本自己的三个坑），
见 DESIGN §8.47 —— 其中"引号会丢"那一条曾在序列中间崩掉并在对端留下活控制器。

**多 I/O 队列（§8.49）**：target 真的拥有 8 个 queue pair（每条队列独立 capsule ring 与
in-flight 表），initiator 按对端授予数建队列。对端证据：方向 A 是 4/4 条队列各自建连并
同时各跑一条命令；方向 B 是 Linux 主机建 8 条、命令分散在 6 条上。自检 F5 默认就用 4 条队列。

**discovery（§8.50）**：`nvme discover` 能列出我们（对端实测 `DISC: the discovery log names
nqn.2024-01.local.rdma:windows-nd`，本机 target `discLogReads=3`、`controllers=2`），
我们自己的 host 也能用 `-discover` 读 Linux nvmet 的发现日志。discovery 与 I/O 是**两个
控制器**，所以 target 用 `-serve N` 连续服务（默认 1，保持 F7 的"主机消失即退出"断言）。

**DH-HMAC-CHAP（§8.51）**：`-authkey <DHHC-1:..>` 让 target 要求认证（Connect 结果置 ATR bit 17），
认证之前除 fabrics 之外的命令一律回 `0x4191`；host 侧看到 ATR 就自动完成
Negotiate→Challenge→Reply→Success1（有控制器密钥时再加 Success2）。
密码学是自研的 Montgomery 模幂——Windows 的 CNG **实测**拒绝自定义 DH 群
（`STATUS_NOT_SUPPORTED`），也拒绝导入不匹配的私钥（`STATUS_INVALID_PARAMETER`），
而 ffdhe 群参数是从 RFC 7919 原文抓取并逐条验证的。`.\f5_interop.exe -genkey` 生成密钥，
`.\run_f5_auth.ps1` 跑六个用例（含"错密钥必须被拒"和"无视 ATR 必须被 gate 拒"）。

**一个真能用的卷（§8.53）**：`-nsfile F:\x.img` 把 namespace 变成那个文件。文件大小决定容量。Flush 和 FUA 会将数据持久化，Windows 目标端可以独立读回校验。
```powershell
# Windows：target 用文件当 namespace（-serve 0 = 不限控制器数）
.\f5_interop.exe -target 192.168.100.2 4420 -serve 0 -nsfile F:\nvmeof-ns.img
# 对端（桥接窗口里）：
~/f5_dirb_demo.sh 192.168.100.2 4420 nqn.2024-01.local.rdma:windows-nd
# 然后在 Windows 上直接读那个文件：偏移 4096 处是主机写进来的文本，
# LBA 3000 / 3100 处是 write-zeroes 与 dsm deallocate 清出来的零。
```

同一轮里 `linux/f5_nvmet_ref*.sh` 把 nvmet 当规格，逐行量出参考答案（日志页 LID 策略、
带数据缓冲的 Get Features 一律 `SGL_INVALID_DATA`、Set VWC 必须拒、DSM 的 AD 位在 CDW11），
并据此修掉了三个"我们两端自测永远一致"的差异 —— 其中包括一条**会把控制器挂死**的：
`nvme persistent-event-log` 触发的 0 字节 RDMA Write 永不完成，把 admin 队列停死，
主机 7.6 秒后 Keep Alive 超时并拆链。

互操作的操作步骤、链路脚本与回滚见 `INTEROP_F5.md`；结论与缺陷清单见 DESIGN §8.46、§8.47、§8.49、§8.50、§8.51、§8.53、§8.54。

**Windows 上的 NVMe-oF 盘符（§8.54）**：`mount_nvmeof.ps1` 让我们自己的 initiator 扮演
Windows 缺失的那个角色（客户端 SKU 没有内置 NVMe-oF initiator）：
```powershell
# 从 Linux nvmet 取回 64 MiB 命名空间 -> 包成 fixed VHD -> 挂成 X:
.\mount_nvmeof.ps1
# 不想要 Linux 时，用我们自己的 target 当源：
.\f5_interop.exe -target 192.168.100.2 4420 -serve 0 -nsfile F:\nvmeof\target-ns.img
.\mount_nvmeof.ps1 -TargetIp 192.168.100.2 -Subnqn nqn.2024-01.local.rdma:windows-nd
# 在 X: 里写文件，然后回推（bytes 走 NVMe-oF/RDMA 回到对端命名空间并 FLUSH）：
.\mount_nvmeof.ps1 -Unmount
```

它是**真的 Windows 卷**（NTFS、资源管理器可见、可读写），但**不是活动块设备**：
写入要等 `-Unmount` 才回推。实测一整圈对得上 —— Linux 读回 64 MiB 的 sha256 与本机镜像
逐字节相同，重新挂载后文件仍在、2 MiB 随机文件校验和不变。

**通过用户态 iSCSI 桥实时访问远端盘（§8.55）**

Windows 自带的 iSCSI 发起端连接本机的用户态桥，后者通过 NetworkDirect 访问远端 RDMA 命名空间。
`src/nvmeof_iscsi.h` 是那个 target，后端直接调同一进程、同一条队列对上的 NVMe-oF initiator
——没有第二个连接、没有 IPC。

```powershell
# 我们的 NVMe-oF initiator 接到 Linux nvmet，同时把结果用 iSCSI 暴露给 Windows
.\f5_interop.exe -initiator 192.168.100.5 4420 192.168.100.2 `
                 -subnqn nqn.2024-01.local.rdma:linux-nvmet -iscsi 3260
# Windows 自带的 iSCSI 发起端登录
iscsicli AddTargetPortal 127.0.0.1 3260
Connect-IscsiTarget -NodeAddress iqn.2024-01.com.nvmeof:bridge0 -IsPersistent $false
Get-Disk | Where-Object BusType -eq 'iSCSI'      # -> NVMEOF iSCSI-NVMeoF, Online, GPT
```

从"登录就卡死"到"盘出现"之间一共修了 **7 个 bug**，根因是**收到的 PDU 没有跳过 data segment
的 4 字节对齐填充**（RFC 7143 §11.7 的 DataSegmentLength 不含填充）：discovery 的 login 文本
正好 88 字节（4 的倍数，无填充），**普通会话是 127 字节**，漏掉那 1 字节之后每个 PDU 都错位，
initiator 第二个 Login Request 的 opcode 落进了我们的 flags 字段，被读成 NOP-Out，
于是 Windows 一直等一个不会来的 Login Response。其余六个（单会话串行、MaxCmdSN 不前进、
发送侧同样漏填充、短传输报 residual 0、我自己改多线程时把已注册缓冲换成空 vector、
以及"日志只记发送不记接收"的盲区）逐条记在 DESIGN §8.55。

**1 TB 真盘（§8.56）：Linux 上那块 SSD，变成 Windows 的 `E:`**

```
Get-Disk | ? BusType -eq iSCSI
Number FriendlyName        PartitionStyle OperationalStatus SizeGB IsReadOnly
     3 NVMEOF iSCSI-NVMeoF GPT            Online            931.51       True
分区：300 MB ESP + 16 MB MSR + 931.2 GB NTFS -> E:，顶层 60 项，时间戳是真的
```

- **内容是真的，两次字节级对照**：经 `E:` 读一个文件（`fsutil file queryextents` 拿 LCN，
  加分区偏移算出绝对 LBA 1073520）与 Linux 侧裸读同一 LBA，sha256 都是
  `dec615ae…5dd397`；ESP 引导扇区（LBA 40）两侧也都是 `802b1462…a2452293`。
- **零写入，由盘自己证明**：SMART `Data Units Written` 挂载前后**都是 32884752**，
  而 `Data Units Read` 从 144240893 涨到 144241018。747 条 CDB 里只有**一次**写尝试
  （Windows 想写 NTFS 脏位，LBA 651264），被桥按只读拒成 CHECK CONDITION。
- 1 TB 实盘测试使用桥的默认只读模式。MODE SENSE 返回写保护位，桥在 SCSI 层拒绝 WRITE。
- 最后一段路是链路：`src/interop_link.ps1 -Action Up` 把一个 CX3 口桥进 LAN 段，
  让对端的软件 RoCE 能 ARP 到；收工用 `-Action Down` + `-Action RestoreMtu` 把绑定还给系统。

全部实测输出（含拆除步骤与踩到的三个坑）见 `EVIDENCE-1TB.md`。

## 装成 Windows 服务

桥是这套东西里唯一"应该一直跑着"的部分：Windows 自带的 iSCSI initiator 连上它，远端盘就出现。
`install.ps1` 负责拷贝 exe、注册服务（自动启动 + 失败重启）并启动；`uninstall.ps1` 负责停服务、
登出 iSCSI 会话、删掉两个目录：

```powershell
cd <repo>\src
# 默认只读；要允许写就加 -ReadWrite
.\install.ps1 -Target 192.168.100.5 -Subnqn nqn.2024-01.local.rdma:linux-nvmet `
              -RdmaLocal 192.168.100.3 -IscsiPort 3260

iscsicli AddTargetPortal 127.0.0.1 3260
# 配服务用 -IsPersistent $true：后端消失时桥会退出并被重启，持久会话才能让
# Windows 在桥重新监听之后自己登录回来。
Connect-IscsiTarget -NodeAddress iqn.2024-01.com.nvmeof:bridge0 -IsPersistent $true
Get-Disk | Where-Object BusType -eq 'iSCSI'

.\uninstall.ps1
```

| | |
|---|---|
| 安装到 | `%ProgramFiles%\nvmeof-windows-nd\`（exe + `bridge.conf`，一行一个参数） |
| 日志 | `%ProgramData%\nvmeof-windows-nd\bridge.log` |
| 服务名 | `nvmeofNdBridge`（可用 `-ServiceName` 改） |
| 命令行 | 整条桥的命令行放在服务的 ImagePath 里，`sc qc nvmeofNdBridge` 可查 |

四点部署前要知道：

- **两端都要调，否则桥会显得很慢，而那不是它的错**：Windows 的 initiator 在**写方向**每个
  Data-Out PDU 收 **~16-20 ms 固定开销**，所以"每条多搬点"就是唯一的提速方向，而且两端必须
  同时放大，否则协商取小值：
  1. initiator 注册表 `HKLM\SYSTEM\CurrentControlSet\Control\Class\{4D36E97B-E325-11CE-BFC1-08002BE10318}\0009\Parameters`：
     `MaxTransferLength=4194304`、`MaxBurstLength=4194304`、`MaxRecvDataSegmentLength=1048576`。
     **这些值只在设备实例重新启用时才会重新加载**，`Restart-Service msiscsi` 不够：
     `Disable-PnpDevice -InstanceId ROOT\ISCSIPRT\0000 -Confirm:$false` 再 `Enable-PnpDevice …`。
     这些 `src/tune_initiator.ps1` 都替你做了：`-Show` 看当前值、`-Apply` 写入、`-Restore` 还原。
     它自己按驱动描述找设备实例（不去猜 `0009` 这个后缀），把原始值**一次性备份**到
     `%ProgramData%\nvmeof-windows-nd\initiator-tuning.json`（已存在就永不覆盖），`install.ps1`
     会直接调用它（`-NoTuneInitiator` 可跳过）；`uninstall.ps1` 从备份还原，所以卸载后机器回到原样；
  2. 桥侧突发尺寸：`-iscsimbl 4194304 -iscsichunk 1048576`（`install.ps1` 已默认传，
     参数名 `-MaxBurstLength` / `-MaxSegmentLength`）。实测效果：4 MiB 读 **11.9 → 81.9 MB/s**，
     4 MiB 写 **约 900 → 69 ms**，全部逐字节验证（DESIGN §8.68）。
  第二项**不等于**读方向也会变快：扫遍 64 KiB…1 MiB（DESIGN §8.70）后，桥的 Data-In 总时长
  基本不动（每个 4 MiB 约 27-34 ms），因为成本是按字节算的；而 1 MiB PDU 是这一组里**最慢**的
  （多出 17-25 ms 的单 PDU 窗口停顿）。256 KiB 才是甜点，而它正是 Windows 默认开出来的值。
  经这个 initiator 的单个会话上限约 **70-80 MB/s**，与命令形状无关；而且队列深度**恒为 1**——
  桥的 `-iscsitime` 会打印实测高水位，所以"多开几个线程"可以查证而不必假设
  （实测 8 个并发读者**更慢**：17.3 MB/s 对 77.7 MB/s）。
- **对端不在时服务会重试而不是退出**：`install.ps1` 会带上 `-backendretry 15`，所以 NVMe-oF
  target 还没起来时服务保持 `Running`，等它出现后自己连上，而不是退出后被 SCM 每 5 秒重启一次。
  已验证：连续三次失败（每次都会释放它占用的设备、队列与注册内存），随后对端出现，桥**无需重启**
  就接上了。
- **中途消失的后端会让桥主动退出，这是有意的**：实测 NVMe-oF target 进程一没，之后每次提交都是
  `ND_CANCELED`，队列对等于永久损坏——把 target 重新起来也没用，盘会一直报错（写
  `Data error (cyclic redundancy check)`，读 `fatal device hardware error`），而桥看上去一切正常。
  现在桥连续三次 NVMe 失败就结束会话并**非零退出**，SCM 因此会重启它、`-backendretry` 会重连
  （DESIGN §8.66）。实测：杀后端 → 18 s 后桥自己退出 `EXITCODE=1`；重启后端与桥 → 会话回来、
  盘 Online、2 MiB 写三条证据逐字节一致。配 `-IsPersistent $true` 的 iSCSI 会话，Windows 会自己
  重新登录，盘自己回来。
- **服务运行时日志文件是被占用的**（`Get-Content` 会报 "used by another process"）。要读就先
  `Stop-Service`，或者把 `-log` 指到别处再拷贝。这是已记录的局限，不是疏忽——见 DESIGN §8.62(2)。
- 服务只跑**桥**，它仍然需要一个 NVMe-oF target：那台 Linux，或者同一个 exe 再开一个 `-target`
  （服务的端到端验证就是这么做的：安装 → 供一个已知图案 → `0 / 65536 字节不符` → `Stop-Service`
  → 干净地 `exiting (rc 0)`）。

## 测试硬件

TCP 使用普通 IP 网络。F5 的 `-simconnect` 在进程内运行，StorPort 模拟驱动在开启测试签名的 x64 客机中运行，两项模拟测试都可以在没有 RDMA 网卡的机器上完成。Windows 端的硬件 RDMA 记录使用 ConnectX-3 Pro 和 WinOF NetworkDirect 提供程序。Linux 互操作环境使用本地对端和软件 RoCE（`rxe`）。[实验拓扑](INTEROP_F5.md)

## Windows 内核驱动测试

TCP 复测手册涵盖 x64 微型端口的编译、测试签名、连接 Linux 测试命名空间以及数据校验。StorPort 模拟驱动有独立的构建选项（`--rdma-sim`）、INF 和设备 ID，每次加载驱动都会重新创建内存盘。[TCP 复测手册](evidence/nvmetcp-perf-2026-11-28.md) · [StorPort 模拟测试](evidence/rdma-storport-sim.md)

早期内核探针在 ConnectX-3 Pro 上验证过单项操作。D0 完成一次 4 KiB NDK 读取，数据逐字节一致。另一次双口测试完成了连接握手，首个 `NdkSend` 在提供程序内挂起。D1 验证了 Windows 枚举内存 LUN 并挂载 NTFS。[D0 硬件读取](DRIVER-D0.md) · [NDK 回环记录](evidence/NDK-LOOPBACK-2026-10-18.md) · [D1 内存盘](DRIVER-D1.md)

## 许可

项目代码采用 Apache License 2.0，条款和版权声明见仓库正文。[LICENSE](LICENSE) · [NOTICE](NOTICE)

第三方材料保留各自的许可。`ref/` 中的 Linux 头文件用于校对协议常量，不参与驱动编译。[第三方材料说明](THIRD-PARTY.md)
