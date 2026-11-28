# Windows kernel namespace and PnP validation

A test-signed x64 StorPort driver connected Windows Server 2025 (26100.32230) to a stock Linux nvmet-tcp target. A separate Linux guest used its in-kernel NVMe/TCP initiator on the same namespace. The target used a temporary sparse file on a 512-byte loop device. Its 4,295,032,832 logical blocks occupy 2 TiB + 32 MiB.

| Check | Observed result |
|---|---|
| Capacity | Windows Get-Disk and Linux blockdev both reported 2,199,056,809,984 bytes. READ CAPACITY(10) returned a last LBA of 0xffffffff. READ CAPACITY(16) returned 0x10000ffff with 12-, 16- and 32-byte allocations. |
| Addressing | READ/WRITE(12) addressed LBA 1024. READ/WRITE(16) addressed LBA 4,294,968,320, which has the same low 32 bits. Distinct FUA writes survived a flush. Two sectors straddling 0xffffffff and the final sector also matched independently on Linux. Both out-of-range reads returned CHECK CONDITION. |
| PnP | An intermediate driver caused bugcheck 0xCE on removal. The dump contained an execution address inside the unloaded nvmeofnd2 image. With the virtual miniport registration, passive removal callback and worker joins in place, the final package passed six disable/enable cycles in one boot. The disk disappeared and returned each time. The addressing checks ran after every cycle. |
| Delayed target | The Windows adapter remained started with the target offline. Disable and enable completed while discovery was pending. Re-exporting the same namespace made the disk appear without another PnP command. |
| Restart and volume | The RAW namespace appeared automatically after reboot. A 24 MiB GPT partition starting at byte 2,199,024,304,128 was then formatted as NTFS. A second ordinary reboot restored drive P:, its disk GUID, its partition GUID and its flushed 4 MiB file. After Windows offlined the disk, Linux mounted the same NTFS volume read-only and verified SHA-256. |
| RDMA simulator | The StorPort simulator mounted its 48 MiB RAM disk, ran the existing cache and disconnect suite, reopened once, and verified 3,072 blocks. The pre- and post-recovery file hashes matched. |
| Native NDK probe | A separate demand-start kernel service loaded and unloaded three times on each of two virtual NICs. Each NIC returned 0xC0010011 on adapter open. Each run recorded provider release. The C and C++ regression tests checked batched completion ownership, status and byte counts, admin CQE identity, and negotiation of queue depth. |

The NTFS file SHA-256 was `4dcfaf7c4555bfbdd4784e463ade766da757b7b5f996d48844c1688514c7554e`. The installed test-signed TCP miniport was version 1.0.3.0 with SHA-256 `0dcc13ba2696a8bd4298f350d34c1ce25283b3a546fda8d211299dd42b89be50`.

The [large-namespace test](../tools/test_nvmetcp_large_namespace.ps1) requires a dedicated RAW namespace of the stated size. Supply its disk number, configured subsystem NQN and the explicit write-test switch. Run the check before creating a partition. [Simulator procedure](rdma-storport-sim.md)

The native NDK module exercises RDMA administration. A later native RDMA build mapped a disk over the two physically linked ports of a Windows ConnectX-3 Pro. Windows-to-Linux physical mapping, discovery of multiple namespaces and native RDMA throughput parity with Linux remain open. [Hardware results](native-rdma-connectx3-2026-11-29.md) The TCP results above cover NSID 1 and establish functional behavior on this lab topology. No throughput measurements were taken in this run.

Windows callback contracts used here are documented in [virtual miniport initialization](https://learn.microsoft.com/en-us/windows-hardware/drivers/storage/initialization-of-storage-virtual-miniport-drivers), [HwStorFreeAdapterResources](https://learn.microsoft.com/en-us/windows-hardware/drivers/ddi/storport/nc-storport-hw_free_adapter_resources) and [NdkCloseObject](https://learn.microsoft.com/en-us/windows-hardware/drivers/ddi/ndkpi/nc-ndkpi-ndk_fn_close_object).
