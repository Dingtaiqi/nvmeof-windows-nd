# Windows 与 PVE 的跨机存储回归

2026-12-02，Windows 11 工作站通过 Realtek 千兆以太网连接 PVE 的 Linux 来宾。PVE 物理端口为 Intel I219-LM，Windows 未枚举到 RDMA 适配器。两项测试均使用临时文件。

| 发起端 → 目标端 | 实际路径 | 结果 |
| --- | --- | --- |
| Windows 用户态 → PVE Linux | Windows Winsock 测试程序复用项目 `src/nvmeof_tcp_standard.h` 的线协议函数，直接连接 Linux 内核 `nvmet-tcp`。发起端先验证子系统 NQN、命名空间 UUID、容量及扇区大小，再开始写入。 | 6 轮，每轮更换 8 MiB 数据。每次提交 128 个 64 KiB 写请求并 Flush，Linux 独立校验镜像，再从新连接读回。三方 SHA-256 均一致。第 4 轮在写入和读回之间撤下并重新发布了同一个测试导出。Linux 入站抓包确认源地址来自独立 Windows 工作站。 |
| PVE Linux 测试发起端 → Windows F5 | 项目 Python 测试发起端通过两条跨机 TCP 流连接 Windows 上的 `f5_interop_rust_file.exe -simpeer`。Windows 用户态转发器连接仅监听本机回环的测试提供程序，F5 执行 Rust 文件后端及队列提交代码。 | 3 轮，每轮新建 64 MiB 镜像，各完成 1,024 个 64 KiB 写请求、一次 Flush 和 1,024 个读请求。Linux 源、Linux 读回及 Windows 镜像哈希相同。第 1 轮在目标退出后校验镜像，第 2、3 轮在目标运行期间用共享读取句柄校验。 |

Windows 软件提供程序构建为 `3a6cf52`，可执行文件 SHA-256 为 `b6e9b77e13311e90d48444946b2bdbe0f98351cb7b9d4d61617631a0319a2447`。两项测试都在用户态发起或处理 Windows 侧请求。Windows StorPort 驱动通过物理 RDMA 网卡连接独立 Linux 的磁盘映射和性能仍待实测。

| 轮次 | Windows 发起的 NVMe/TCP，SHA-256 | Windows F5 软件目标，SHA-256 |
| ---: | --- | --- |
| 1 | `4ba2826c9b9b9a9aefeffec86618a68cde4242e2c8daa6ea26fd6f34cf27331d` | `37055d715013e7502ec380db7b9a6814cc66c3a63152234ce8c75b031ddfc762` |
| 2 | `25e5899bf6c60f79f89410348487d73d2885c5d49cfa23cda3901ad2788dc23d` | `8c2aae4542d908532bf7130f3dfbcbd0f9e6c5f0e157209f97aca24529c2f6f1` |
| 3 | `e13dd247103f87007c84bf34b4e2c2066cd4ca603617203f1127f07846c33701` | `7665d8574d754463ab9a1b2a7aef9c3eb130f14d7b4a15873fd9c0e078ec2288` |
| 4 | `77b6a8538ddb03dc67b107d3661041ac15ebc25eb5b6ac7c92802a04e6bd146f` | — |
| 5 | `ecb07316f56dfbe94c23462a6c4c43bd0569b40f0f0fc5cd671bbfd2d0a391ae` | — |
| 6 | `57a52acce1e8f0004af7eaf49ddf1661f2b4d5d21af2c99fab3a61c45f659c43` | — |
