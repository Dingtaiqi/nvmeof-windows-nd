# NVMe/RDMA and Windows volume validation

## Windows drive mapping

The Windows lab guest discovered a 384 MiB namespace with 4,096-byte logical sectors using the test-signed NVMe/TCP StorPort miniport. The namespace UUID was `765af378-8d5a-4e05-bc82-d58e0399a385`. The guest saw the virtual device as `NVMeoFND TCP REMOTE LUN`. Its Windows bus type was `Fibre Channel` and two established sockets to the lab target confirmed the NVMe/TCP data path.

The scratch disk was initialized as GPT and mounted as NTFS `W:`. The test wrote 32 MiB using `WriteThrough`, called `FileStream.Flush(true)` and verified the file by SHA-256. The disk passed an offline/online cycle with the same partition GUID and file hash.

An ordinary reboot reproduced Device Manager Code 10 and the remote disk was absent. After the guest network was ready, disabling and enabling the failed lab adapter restored the disk. The same disk and partition GUIDs were present, Windows restored `W:` without reassigning the letter, and the hash matched. Automatic drive availability at startup remains open. See the [earlier TCP startup investigation](nvmetcp-perf-2026-11-28.md) for driver-load timing and previous attempts.

After Windows offlined the disk and shut down, Linux opened the same namespace via NVMe/RDMA. Linux set the block device and partition read-only, mounted with `ntfs3 -o ro`, and independently read the complete file from partition `7dfc943e-77a2-4db7-ac21-7f2702562e90`. All three checks returned the same SHA-256:

```text
d405de889588fdc82b4b78185d2b28dd4a9d7a0126b720b63b99ddd782fc40b6
```

The tested Windows SYS SHA-256 was `ef0a0ab535760ea413f06bfb5ff04bd2c02ce12940315dc3cdc373278e6cbf68`. The same SYS previously passed a TCP connection reset and reconnect, FUA write and explicit Flush on a separate raw namespace. The drive-letter test used a separate RAM-backed namespace. The two temporary listeners and both Soft-RoCE devices were removed after validation. [TCP regression results](nvmetcp-perf-2026-11-28.md)

## Windows RDMA changes

The F5 Windows user-mode target reads up to eight available completion entries per NetworkDirect call. The I/O loop still dispatches one entry per queue per turn. The ordered per-queue buffer preserves request contexts, status and bytes transferred, and context-specific waits read buffered entries before querying the provider. Diagnostic per-command timing keeps the scalar provider read. Queue sends, receives, reads and writes reuse the local memory-region token acquired at registration. The F5 build now enables `/O2`. [NetworkDirect completion queue API](https://github.com/microsoft/NetworkDirect/blob/master/docs/IND2CompletionQueue.md) [Memory region API](https://github.com/microsoft/NetworkDirect/blob/master/docs/IND2MemoryRegion.md)

The [completion queue self-test](../src/rdma_cq_selftest.cpp) compiled with `/W4 /WX /O2` against official NetworkDirect 2.0.1. With 64 already available entries it counted 64 scalar provider calls and eight batched calls. It also passed ordered delivery, context-specific waits, errors, partial batches and queue reuse. F4, F5, F6 and F7 compiled. The six offline repository suites passed. The provider-call count is a software test result.

The existing Windows NDK loopback probe now builds from a standalone checkout. The build supports `ND_VS_DIR`, `ND_WDK_ROOT`, `ND_WDK_VERSION` and `ND_K_OUT`. WDK 10.0.26100.0 compiled and linked `nvmeofk_lb.sys` with pre-existing warnings. The unsigned result is a build-only probe. The lab had no active Windows RDMA provider, so no Windows RDMA volume or Windows-to-Linux RDMA throughput, latency or recovery measurements were obtained.

## Native Linux software RDMA reference

On a single Proxmox host, two Ubuntu guests with kernel 7.0.0-43-generic used Soft-RoCE on an isolated VirtIO bridge. The target used stock `nvmet-rdma` with a tmpfs backing file. The client confirmed `transport=rdma` and one I/O queue plus one admin queue. Fio 3.41 ran one direct sequential job with a 2-second ramp and 6 measured seconds per case. All 18 read/write cases passed, covering 4 KiB, 64 KiB and 1 MiB at QD1, QD8 and QD32. A 32 MiB write and CRC32C readback at QD32 with 4 KiB blocks and a separate NVMe Flush also passed.

| QD32 workload | Read MiB/s | Write MiB/s | Read completion p99 (ms) | Write completion p99 (ms) |
|---|---:|---:|---:|---:|
| 4 KiB | 200.41 | 190.01 | 1.139 | 1.204 |
| 64 KiB | 390.95 | 470.45 | 8.716 | 7.242 |
| 1 MiB | 415.88 | 483.18 | 114.819 | 90.702 |

This is a single software RDMA run on the lab host. A Windows parity run requires an active Windows provider and repeated tests at matching topology, queue count, block sizes and workloads. Compare throughput, completion p99 and CPU cost, alongside namespace identity, sector geometry, file integrity, Flush/FUA, reconnect and unassisted startup.

## Reproduction and evidence

### Windows decoding of Linux namespace geometry

Linux `nvme id-ns -b` captured the 4,096-byte Identify Namespace response over
Soft-RoCE from a temporary 384 MiB namespace. The Linux block device reported
4,096 bytes per logical sector and 402,653,184 bytes in total. The response
SHA-256 is `efd68ccf0a3aeb384b6ab1b68092797b8d136ecb692212942bcd2971c86bfe69`.

Replaying this page through the Windows RDMA geometry decoder and the bridge's
READ CAPACITY(10) encoder produced 98,304 blocks, last LBA 98,303 and 4,096 bytes
per block. The previous F5 code read the metadata byte as the size exponent
and would have reported 48 MiB. F5 now uses the selected LBA format for the
bridge and for the byte lengths in RDMA commands. The read-only filesystem
survey still parses 512-byte-sector disks only.

Wire regressions exercise 512-byte and 4 KiB sectors, active format 17, metadata,
unusable geometry and an unrepresentable byte capacity. The iSCSI regression
also checks the sentinel that prompts a large-disk initiator to request READ
CAPACITY(16). The negotiated I/O queue count now honors the smaller of the
submission and completion grants. The initiator creates the corresponding
NetworkDirect queue pairs after negotiation. Asymmetric grants were tested
offline. The Windows SDK build and all six offline suites passed. Windows
NetworkDirect enumeration returned zero local addresses for the live I/O test.

### Build commands and artifacts

- Build F5 with `src/run_f5.ps1 -BuildOnly` using the x64 tools for [NetworkDirect 2.0.1](https://www.nuget.org/packages/NetworkDirect/2.0.1). Point `ND_NDUTIL_INC` and `ND_NDUTIL_LIB` at the SDK's include and x64 library directories.
- In an x64 developer prompt, run `cl /nologo /W4 /WX /O2 /std:c++17 /EHsc /I"%ND_NDUTIL_INC%" src\rdma_cq_selftest.cpp /link /LIBPATH:"%ND_NDUTIL_LIB%" ndutil.lib ws2_32.lib` to compile the standalone completion test, then run it. Run `src\driver\build_k.cmd` for the NDK probe.
- The local evidence archive contains the raw fio cases, CRC and Flush results, Windows enumeration and drive proofs, the Linux read-only file check, build logs, and the guarded scripts used on the disposable lab guests. Its SHA-256 manifest covers the included files.
