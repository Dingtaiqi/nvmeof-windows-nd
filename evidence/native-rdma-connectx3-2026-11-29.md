# Native Windows NVMe/RDMA on a ConnectX-3 Pro physical loopback

Windows 11 Pro for Workstations (build 26200) enumerated an 80 MiB F5 file export as a StorPort disk. The native kernel initiator and user-mode target ran on the same workstation. A cable joined the two ports of an HP 544+FLR-QSFP / ConnectX-3 Pro using WinOF 5.50.14740.1. The initiator selected port 18 at `192.168.100.3` and the target bound to port 30 at `192.168.100.2`. The negotiated link speed was 40 Gb/s. This run measured data integrity and did not benchmark throughput.

## Physical disk checks

| Operation | Observed result |
|---|---|
| Connect and identify | The admin and I/O queues opened through the vendor NDK provider. The target reported RDMA Read limits of 1 in each direction. The initiator observed provider private-data capacity 148, accept format 0 and receive queue size 32. |
| Enumerate | `Get-Disk` reported disk 6, 83,886,080 bytes, serial `NDVMEOF0000000000001` and UniqueId `NVMeoFNDAF698CE7B8E88CDE8CB55BD12A1AD6E3`. |
| Read a known region | A 64 KiB read at byte offset 1,048,576 matched the marker seeded directly in the new backing file. SHA-256 `f50ae8ed76f438b3060771b13204e37fea7af0847be041ec25bd629709ef6b0f`. |
| Write with FUA | A 128 KiB SCSI WRITE(10) at byte offset 2,097,152 completed. A direct target-side file read matched before the explicit SCSI Flush. |
| Flush and read back | The Flush completed and host SCSI readback matched SHA-256 `0669c1117292bd88f6d41e3f88880bbce193e871b79dad85f149e349e60ede82`. After the workstation restarted, an independent read of both regions of the backing file matched their original digests. |

[Target log excerpts and post-reboot readback](native-rdma-connectx3-2026-11-29.txt)

## Filesystem and recovery

The workstation bugchecked during the filesystem phase. Sector 1 of the backing file contained zeros after reboot. This first physical run therefore establishes raw block I/O only. An earlier dump and the filesystem-phase dump both locate an integer divide exception at offset `0x5cdf` in the previously installed TCP miniport `nvmeofnd2.sys`. The older installed binary had SHA-256 `fec3c8ba35efd2eae22cb2a4cc930fea23ef43df211276037281b7614070cec8`.

After removal of the native RDMA device and package, an attempt to disable the old TCP devices online caused a second bugcheck, `0xCE`. The fault address fell within the unloaded TCP driver's image range. After restart the pre-existing TCP disk returned under its original volume identifier. A physical retest after updating the TCP driver completed NTFS and target-process restart recovery (below). Separate physical hosts, cable-loss recovery and a Windows RNIC to Linux target remain open.

On a separate Windows Server 2025 test VM, the updated fixture verified a 128 KiB FUA write, Flush, readback, malformed completion recovery and a flushed NTFS file. Both checksums after recovery matched their originals. In a second configuration the guest mapped an 80 MiB scratch file on another Windows host using the software test transport. The target independently extracted the 128 KiB NTFS file. Restarting the F5 process caused one successful controller reopen, preserved the disk UniqueId and restored the same file at `T:\native-peer.bin` with SHA-256 `0669c1117292bd88f6d41e3f88880bbce193e871b79dad85f149e349e60ede82`. [Guest transcripts](native-rdma-connectx3-fixture-2026-11-29.txt)

## Packaged driver on physical hardware

After the [workstation TCP upgrade](windows-tcp-upgrade-2026-11-29.md), the signed 0.1.0.3 RDMA driver listed below mapped a fresh 80 MiB file on the same two ports. Disk 6 had UniqueId `NVMeoFNDAE8C77E80D7B868EA70A701C95F9E8E0`. The seed read, 128 KiB FUA write, independent target read before Flush, Flush and host readback passed. Windows initialized GPT on this disposable disk, formatted NTFS and flushed `T:\native-peer.bin`. Its SHA-256 was `0669c1117292bd88f6d41e3f88880bbce193e871b79dad85f149e349e60ede82`.

After the disk was taken offline, F5 was stopped and restarted on the same image. The native driver recorded one automatic reopen with status 0. Windows brought the same disk online again and read the same NTFS file and SHA-256. The vendor provider again reported capacity 148, receive queue size 32 and one inbound read. Port counters advanced during the run. After F5 stopped, GPT header and entry-array CRCs on the backing image verified. An independent NTFS reader extracted the 131,072-byte file directly from the image and returned the same SHA-256. [Recorded physical results](native-rdma-connectx3-2026-11-29.txt)

## Build identification

| Component | SHA-256 |
|---|---|
| Native driver candidate loaded during the hardware I/O run | `11ccc92713f915e58dd955951263187fe4f56fd89b4d8d9ddc8be1c11e0a813d` |
| F5 target used on hardware and in the two-host regression | `0cccc8c4879835a5428509ac1ac74046266d77c9050127d520fa5718d107282c` |
| Packaged native test-signed driver, INF 0.1.0.3 | `56667b68a16e0b89fac913b7dc8043e571d91eccfb48004de779fd643fadfc8e` |
| Test-provider build used for final Windows guest regressions | `48bff7e57b1419da75ed7e9a1467bf6445a72c6619b236b8f60c7b3d32959855` |

F5 now gets the incoming connection's read limits before accepting either queue. Updating F5 alone did not complete the hardware handshake. The native initiator then queried the provider for the required private-data capacity and retrieved the accept data in a second call. Together these changes allowed the hardware disk test above to complete. The packaged revision also validates the capacity returned by the second call before using the reply. The QA provider exercised that revision in the VM. The hardware provider reported 148 in both calls during the candidate run. This value describes provider capacity, not the NVMe accept structure's wire length. [Microsoft NDK connection data](https://learn.microsoft.com/en-us/windows-hardware/drivers/ddi/ndkpi/nc-ndkpi-ndk_fn_get_connection_data) · [Microsoft NetworkDirect read limits](https://github.com/microsoft/NetworkDirect/blob/master/docs/IND2Connector.md#ind2connectorgetreadlimits)
