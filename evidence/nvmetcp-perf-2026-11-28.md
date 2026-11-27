# NVMe/TCP performance against Linux nvmet

## Test topology

The target and both initiators are guests on one Proxmox host with a Xeon E-2236. Each guest has two vCPUs and uses an emulated e1000e NIC on an isolated bridge. The target and Linux initiator run Ubuntu with kernel 7.0.0-43-generic. The target serves a 512 MiB tmpfs file via stock nvmet-tcp. Identify Namespace reports 131,072 logical blocks of 4,096 bytes. All data-plane traffic stays on the lab bridge.

## Linux initiator reference

This first run used one fio 3.41 job, io_uring, direct sequential I/O, a 2 s warmup and a 10 s measurement per case. The host connected with two NVMe I/O queues and a queue capacity of 64 each. The table reports MiB/s. The post-run fio CRC32C verification passed on a 32 MiB range.

| Operation | Block size | QD1 | QD8 | QD32 |
|---|---:|---:|---:|---:|
| Read | 4 KiB | 14.1 | 54.0 | 68.3 |
| Read | 64 KiB | 98.6 | 206.6 | 242.5 |
| Read | 1 MiB | 214.5 | 253.8 | 266.2 |
| Write | 4 KiB | 14.7 | 58.3 | 84.6 |
| Write | 64 KiB | 94.1 | 215.1 | 277.7 |
| Write | 1 MiB | 279.0 | 305.9 | 303.9 |

A separate single-stream iperf3 run reported 2.253 Gbit/s towards the target and 2.183 Gbit/s towards the Linux initiator. Offloads, request sizes and concurrent connections can yield a different limit from this single-stream sample. These first measurements establish the approximate range. A final Windows comparison requires alternating repeated cases under the same load and topology.

## Protocol interoperability

The existing local TCP target encodes the common header's PLEN as the payload length. A connection opening with that ICReq received zero bytes from Linux nvmet-tcp. An ICReq with total PLEN=128 and HPDA=0 received a standard ICResp with CPDA=0 and MAXH2CDATA=4 MiB. The transport format follows the [NVMe/TCP transport specification](https://nvmexpress.org/specification/tcp-transport-specification/).

A lab probe opened the Fabrics admin queue, enabled the controller, issued Identify, and opened an I/O queue using the returned controller ID. Linux advertised 16 KiB of inline data. The 4 KiB inline write and the 64 KiB and 1 MiB R2T writes each passed a byte-for-byte readback. Linux used C2HData with the success flag to finish all three reads.

## Repeat the comparison

1. On a dedicated Linux target, run `sudo bash linux/nvmet_tcp_lab.sh start <lab-ip>`. This creates the writable scratch namespace on tmpfs. Test only on an isolated network.
2. For the native comparison, run `sudo bash linux/nvmet_tcp_bench.sh <lab-ip> <new-result-directory> 10` from the Linux initiator. Keep its fio JSON, Identify output and kernel version.
3. Build the Windows x64 miniport using `src\driver\build_d2.cmd --unsigned --optimized` with WDK 10.0.26100.0. An isolated Windows test VM can use a locally test-signed package. Sign the SYS first, build the INF catalog with Inf2Cat, then sign the CAT. [Microsoft driver test-signing documentation](https://learn.microsoft.com/en-us/windows-hardware/drivers/install/test-signing)
4. Before starting the device, use `tools\set_nvmetcp_target.ps1` to configure the IPv4 address, subsystem NQN and a stable host UUID. To use the lab target, supply the NQN `nqn.2026-11.dev.ree:nvmetcp-perf`.
5. On the Windows VM, run `tools\run_nvmetcp_bench.ps1 -DiskSpd <diskspd.exe> -OutputDirectory <new-result-directory> -Seconds 10`. Use the x64 release of [Microsoft DiskSpd](https://github.com/microsoft/diskspd/releases). Keep the XML and driver settings from each run.
6. Repeat both clients with the same namespace contents and host load. Compare throughput, IOPS and p99 latency per workload. Keep the block size, effective queue depth, durability flags and number of client workers visible in the result.

The standard mode currently supports one namespace and IPv4 with no header or data digests. The scratch workflow reserves this target for performance and data-integrity checks. The original loopback target remains available when `TargetIPv4` is absent.
