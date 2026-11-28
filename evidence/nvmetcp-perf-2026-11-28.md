# NVMe/TCP performance against Linux nvmet

## Combined build

The test-signed x64 driver built from `0e7979832d83ff0bb5b71d91fa8a4176a5928075` ran two complete 18-case matrices. The Linux initiator ran two matching native matrices. Each case uses one fio 3.41 job, direct sequential I/O, a 2-second ramp, 30 measured seconds and one NVMe I/O connection. The two clients use the same VirtIO topology and the target's default 16 KiB inline data setting. The Windows measurements use `windowsaio` at normal process priority. Linux uses `io_uring`. Windows used the driver's default pipeline limit of 32 commands and 1 MiB per command. There was no registry tuning override.

| QD32 workload | Linux MiB/s | Windows MiB/s | Windows / Linux | Linux p99 ms | Windows p99 ms |
|---|---:|---:|---:|---:|---:|
| 4 KiB read | 479.80 | 270.31 | 56.3% | 0.475 | 0.758 |
| 4 KiB write | 505.98 | 227.09 | 44.9% | 0.496 | 0.819 |
| 64 KiB read | 2,296.56 | 1,382.23 | 60.2% | 1.327 | 2.523 |
| 64 KiB write | 1,653.93 | 957.24 | 57.9% | 1.835 | 2.818 |
| 1 MiB read | 2,366.70 | 1,910.21 | 80.7% | 15.729 | 31.982 |
| 1 MiB write | 1,591.01 | 1,414.59 | 88.9% | 23.200 | 29.098 |

The performance and latency columns are medians of two runs on each client. At QD8 the 1 MiB result was 81.7% of Linux for reads and 90.2% for writes. At QD1 the 1 MiB write p99 was 0.979 ms on Windows and 0.967 ms on Linux. The QD32 results still show a throughput gap and higher tail latency, especially for small requests and 1 MiB reads. The RAM-backed guest fixture measures the protocol path on this host.

Both Windows matrices finished with a 32 MiB write and CRC32C readback at QD32. The first used 4 KiB blocks and the second used 64 KiB. After each run, the native Linux initiator independently verified all 32 MiB before the next workload wrote data.

The combined driver also passed 90 minutes of repeated CRC32C verification at QD32. Every round wrote and read back 32 MiB with a new verification seed. Windows checked the seed in each block header, and native Linux independently verified the last 32 MiB from each phase before it was overwritten.

| Verification block size | Actual seconds | Completed rounds | Written GiB | Read and verified GiB |
|---|---:|---:|---:|---:|
| 4 KiB | 3,600.416 | 4,179 | 130.59 | 130.59 |
| 64 KiB | 1,800.345 | 2,949 | 92.16 | 92.16 |
| Total | 5,400.761 | 7,128 | 222.75 | 222.75 |

The same signed SYS also passed the legacy loopback regression on a clean Windows guest. With `TargetIPv4` absent, it connected to the original user-mode target on `127.0.0.1:4421` and enumerated a 512 MiB namespace with 512-byte sectors. Its default pipeline depth was one and its command chunk size was 4 KiB. All four 4 KiB read/write cases at QD1 and QD8 succeeded, followed by a 32 MiB CRC32C write and readback.

In the 30-second 4 KiB random mixed run at QD32 with 70% reads, Windows reached 124.45 MiB/s aggregate (87.09 read and 37.35 write). Linux reached 415.92 MiB/s (290.85 read and 125.07 write). The two use the same fio parameters and one I/O connection. A separate concurrent CRC test verified a previously populated 16 MiB region while writing and verifying a disjoint 16 MiB region. The Windows driver recorded an eight-command mixed batch and native Linux independently verified the resulting 32 MiB.

The exact combined driver recovered when both TCP connections to the scratch controller were reset. The first application read failed, it built a fresh association, and the next read verified all 32 MiB. Two independent fault injections on the scratch I/O connection exercised the 10-second WSK send deadline and the 30-second receive deadline. The driver logged IRP cancellation completion for both cases. Each interrupted read failed and a fresh read verified all 32 MiB after restoring traffic.

The SCSI pass-through regression also succeeded on the combined driver. It wrote the final 4 KiB of the scratch namespace using FUA, issued a cache flush and read the block back byte for byte. A filtered packet capture recorded the 4 KiB NVMe Write with FUA and Flush for namespace 1. The CRC verification rounds used the first 32 MiB of the namespace.

Plain guest reboot still gave Device Manager Code 10 with problem status `0xC0000001` and zero remote disks. The installed SYS retained its original hash and valid signature. The device's hardware key retained `VirtualDevice=1`. A kernel loader trace recorded `nvmeofnd2.sys` loading 60 ms before `netkvm.sys`, then unloading about 3.11 seconds after its load. This narrows the failure to startup after the image loads. The callback that returned the failure remains unidentified. After the lab network came up, disabling and enabling only the failed miniport node created the remote disk. A subsequent read verified all 32 MiB again.

One 24-second CPU trace during the repeated 4 KiB verification rounds measured 31.57 idle vCPU seconds out of 48 available. The miniport's worker thread ran for 5.05 CPU seconds. The sampled driver leaf functions included `memcpy` and `NvtcpkBatch`. The trace covers repeated fio invocations, their write and verification phases, and the gaps between rounds. The throughput table comes from the uninstrumented matrices.

A separate capture during 4 KiB verification counted 21,744 visible completion capsules in 2,991 unique target-to-client TCP payloads. Of those payloads, 2,909 carried more than one completion capsule, and the largest group held eight. The combined driver requests completion headers one at a time for inline write batches. The capture measures header grouping at the tap and motivates testing a batched receive for inline completions.

An experimental build used a single receive for available completion headers in pure inline-write batches. Each of two repetitions measured 4 KiB sequential writes for 30 seconds per depth on the same VirtIO profile. The comparison uses the two-run medians.

| 4 KiB write depth | Combined MiB/s | Completion receive candidate MiB/s | Combined p99 ms | Candidate p99 ms |
|---|---:|---:|---:|---:|
| QD1 | 37.31 | 35.08 | 0.171 | 0.181 |
| QD8 | 164.17 | 158.82 | 0.322 | 0.336 |
| QD32 | 227.09 | 231.24 | 0.819 | 0.827 |

Windows and native Linux independently verified 32 MiB after each candidate run. The QD32 gain was 1.8%, while QD1 and QD8 throughput fell in this comparison. The 90-minute package uses the original receive condition. The candidate patch and both runs are in the local evidence archive.

The tested SYS has SHA-256 `4a8726955e4b16fec7ee897d46fc2805f249b3759d7cd57a83a9b26747ad3203`. It was compiled with MSVC 14.44.35207 and WDK 10.0.26100.0 at `/O2`. The NVMe/TCP C and C++ self-tests each passed 63 checks and the local offline gate passed six suites. The hosted unsigned build's PE `.text` section matched the test-signed SYS byte for byte. [Protocol and constants CI](https://github.com/Dingtaiqi/nvmeof-windows-nd/actions/runs/46072641163) [Hosted x64 miniport build](https://github.com/Dingtaiqi/nvmeof-windows-nd/actions/runs/46073331606)

## Test topology

The target and both initiators are guests on one Proxmox host with a Xeon E-2236. Each guest has two vCPUs. The first runs use emulated e1000e NICs. The later VirtIO runs use one NIC queue and MTU 1500. The target and Linux initiator run Ubuntu with kernel 7.0.0-43-generic. The target serves a 512 MiB tmpfs file via stock nvmet-tcp. Identify Namespace reports 131,072 logical blocks of 4,096 bytes. All data-plane traffic stays on an isolated lab bridge.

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

## Windows standard protocol baseline

The Windows Server 2025 guest loaded the test-signed x64 miniport built from `000314e` with `/O2`. StorPort enumerated a raw 512 MiB disk with a 4,096-byte logical sector. DiskSpd 2.3 used one thread, unbuffered sequential I/O, a 2 s warmup and a 10 s measurement. The miniport ran one I/O queue at depth 1 and a maximum NVMe command size of 1 MiB. The application used the queue depths below.

| Operation | Block size | QD1 | QD8 | QD32 |
|---|---:|---:|---:|---:|
| Read | 4 KiB | 12.3 | 12.1 | 11.9 |
| Read | 64 KiB | 73.9 | 73.8 | 75.4 |
| Read | 1 MiB | 91.1 | 91.8 | 94.2 |
| Write | 4 KiB | 13.2 | 15.1 | 14.6 |
| Write | 64 KiB | 56.0 | 76.4 | 74.6 |
| Write | 1 MiB | 60.5 | 59.8 | 63.3 |

Fio 3.41 using Windows async I/O then wrote and verified 32 MiB of CRC32C data through the miniport. A native Linux NVMe/TCP initiator also verified the Windows-written bytes before starting its comparison run. Both verification jobs returned error 0.

A packet capture during a 1 MiB DiskSpd write recorded 165 write SQEs for 69,632 bytes and 11 for 4,096 bytes. The resulting pattern was 15 commands of 68 KiB and one command of 4 KiB per application I/O. Each 68 KiB R2T produced two H2CData PDUs of 63,488 and 6,144 bytes. StorPort's default of 17 physical pages matches the observed 68 KiB cap. [Microsoft StorPort configuration documentation](https://learn.microsoft.com/en-us/windows-hardware/drivers/ddi/storport/ns-storport-_port_configuration_information)

## Larger Windows requests and R2T data

The `cf1ef76` build reported 257 physical pages and a 1 MiB maximum application request in StorPort. Its standard H2CData limit follows the controller's advertised maximum up to the size of the current command. A follow-up capture recorded 17 write SQEs, 17 R2Ts and 17 H2CData PDUs, all for exactly 1 MiB.

A five-second Windows QD1 diagnostic sample reached 279.7 MiB/s for 1 MiB writes. The initial Windows matrix measured 60.5 MiB/s for this case, and the paired native Linux run measured 275.5 MiB/s. The five-second sample ran during the packet capture.

A separate single-stream Windows transmit test over the same e1000e bridge sustained 2.215 Gbit/s at the Linux receiver. Windows reported a nominal 1 Gbit/s link speed. The measured TCP transmit rate leaves substantial headroom above the first Windows storage write baseline. [Microsoft NTTTCP usage](https://learn.microsoft.com/en-us/troubleshoot/azure/virtual-network/virtual-network-bandwidth-testing)

The complete 10-second matrix after these changes gave the following 1 MiB results. Windows and Linux also independently read and verified the same 32 MiB of CRC32C data written through the Windows 1 MiB command path.

| Operation | Depth | Windows initial MiB/s | Windows updated MiB/s | Linux MiB/s |
|---|---:|---:|---:|---:|
| Read | 1 | 91.1 | 124.1 | 214.1 |
| Read | 8 | 91.8 | 261.0 | 258.9 |
| Read | 32 | 94.2 | 262.1 | 271.7 |
| Write | 1 | 60.5 | 205.8 | 275.5 |
| Write | 8 | 59.8 | 291.5 | 316.6 |
| Write | 32 | 63.3 | 281.8 | 316.9 |

The change addresses the large I/O request split. At 4 KiB and QD32, Windows still measured 12.2 MiB/s for reads and 17.1 MiB/s for writes, versus 63.7 and 102.1 MiB/s on the native Linux client. This build serves one command at a time on its I/O queue.

## Windows queue depth diagnosis

The `39cc604` build added CID-based receive dispatch for a batch of standard commands. Setting the live Windows driver value to eight while running DiskSpd at application QD32 initially left the effective TCP queue depth at one. The Windows registry retained the value eight, and a network capture counted 4,501 read commands with no overlap. This run measured 12.6 MiB/s and 3,218 IOPS. The original SCSI Inquiry response had CmdQue clear, and the driver attempted to set the LUN queue depth before discovery. Windows documents the first Inquiry for the LUN as the earliest valid time to set that depth. [SCSI Inquiry fields](https://learn.microsoft.com/en-us/windows-hardware/drivers/ddi/scsi/ns-scsi-_inquirydata) · [StorPortSetDeviceQueueDepth](https://learn.microsoft.com/en-us/windows-hardware/drivers/ddi/storport/nf-storport-storportsetdevicequeuedepth)

The `d5fb5f2` build reported successful LUN queue configuration and a peak driver batch of eight. With one WSK send per capsule, the capture still recorded a single outstanding read at each observed submission. A five-second QD32 4 KiB sample gave 14.2 MiB/s read and 19.1 MiB/s write. This distinguishes the miniport's accepted batch size from the concurrency delivered on the network.

A candidate that combined command capsules into one WSK send produced 4,498 TCP payloads containing one 4 KiB read command and one payload containing two commands. The miniport reported a peak batch of two in the 4 KiB runs. A separate Windows fio 3.41 run reached the requested `windowsaio` depth for more than 99.98% of samples at QD8 and QD32. Sequential read throughput was 12.31 MiB/s at QD1, 10.70 at QD8 and 12.74 at QD32. The Windows storage descriptor reported `CommandQueueing=1`. The 32 MiB write and readback passed 4 KiB CRC32C verification. These observations narrow the 4 KiB scaling investigation to delivery into the miniport and how its worker issues commands.

The next candidate declared a 32-request adapter and LUN depth explicitly. A single DiskSpd thread at QD32 still reached peaks of two waiting SRBs and two commands per batch. The first tagged read used the SCSI simple queue action (`0x20`). Running DiskSpd directly with four threads and eight requests each increased the peaks to 32 waiting SRBs and eight commands per batch, and reached 38.6 MiB/s in a six-second 4 KiB read.

The Windows fio benchmark assigned four jobs a disjoint 128 MiB region each. On the same driver, at eight requests per job, the default Windows task priority (7) measured 11.9 MiB/s. A direct launch measured 35.8 MiB/s in seven seconds, and a 12-second task at normal priority (4) measured 36.5 MiB/s. The direct-launch capture saw 1,352 TCP payloads with eight read capsules each and exactly 2,704 read commands per region. Native Linux with the same four fio regions and depth measured 82.0 MiB/s on e1000e. Queue experiments run under the default background task priority are retained as diagnostic history. [Microsoft Task Scheduler priority documentation](https://learn.microsoft.com/en-us/windows/win32/taskschd/tasksettings-priority)

## Boot enumeration

An ordinary reboot of this test guest left the miniport's root HDC device in Code 10 with status `0xC0000001`. The installed test signature was valid and the package stayed selected. PnP rescan left the failed device unchanged. Disabling and enabling the specific already-failed device after startup ran `DriverEntry`, brought up the TCP connection and restored the 512 MiB scratch disk.

A diagnostic build with `STOR_FEATURE_VIRTUAL_MINIPORT` and the documented virtual `HwFindAdapter` signature still reproduced Code 10. In a separate reboot, a `Tcpip` dependency still left the device failed. A delayed lab task checked for this exact failed device, a stopped driver and a reachable target, then enabled it after disabling the failed instance. The device returned to problem code zero and completed 6,321 scratch-disk reads in a two-second DiskSpd sample. The delayed recovery remains a lab workaround. [Microsoft virtual miniport initialization documentation](https://learn.microsoft.com/en-us/windows-hardware/drivers/storage/initialization-of-storage-virtual-miniport-drivers)

The 32-command candidate reproduced Code 10 on reboot, with the service stopped at exit code 1077 and no fresh driver trace values in the registry. With the target reachable, a disable and enable of the failed instance restored the disk. A subsequent fio run verified all 32 MiB. The two custom ETW captures contained trace metadata only. Code 10 remains an open startup issue.

## VirtIO comparison at normal priority

The VirtIO path uses a separate internal bridge with one vNIC queue, MTU 1500, and the same two-vCPU target and namespace. Both clients ran fio 3.41 with one job, direct I/O, a two-second warmup and a 15-second measurement per case. The Windows launcher recorded `Normal`. The Windows driver started with an effective 1 MiB command limit, reported one transport command at a time, and used no `nvmeofnd_chunkkb` override. Both of its NVMe/TCP sockets used the VirtIO interface.

| Operation | Block size | Depth | Linux MiB/s | Windows MiB/s | Windows / Linux |
|---|---:|---:|---:|---:|---:|
| Read | 1 MiB | 1 | 2,038.9 | 1,734.5 | 85.1% |
| Read | 1 MiB | 8 | 2,128.9 | 1,876.2 | 88.1% |
| Read | 1 MiB | 32 | 2,273.6 | 1,912.0 | 84.1% |
| Write | 1 MiB | 1 | 1,719.2 | 1,375.2 | 80.0% |
| Write | 1 MiB | 8 | 1,521.6 | 1,416.9 | 93.1% |
| Write | 1 MiB | 32 | 1,455.9 | 1,443.9 | 99.2% |
| Read | 4 KiB | 8 | 194.0 | 40.3 | 20.8% |
| Write | 4 KiB | 8 | 208.9 | 35.2 | 16.9% |

All 18 cases completed on each client. Windows verified the 32 MiB it wrote using 1 MiB CRC32C units. The native Linux initiator independently verified those same bytes before any further writes. At 1 MiB and QD8 the p99 read latency was 7.37 ms on Windows and 6.91 ms on Linux, and the p99 write latency was 7.18 ms and 6.91 ms respectively.

### Eight-command pipeline

The `7426089` driver measured with `nvmeofnd_pipelinedepth=8` reached a peak batch of eight, with the same VirtIO path, command-size limit and fio parameters. The Windows throughput changed as follows. The Windows and native Linux CRC32C readback each passed again after the measurement.

| Operation | Block size | Depth | Windows depth 1 MiB/s | Windows depth 8 MiB/s | Native Linux MiB/s |
|---|---:|---:|---:|---:|---:|
| Read | 4 KiB | 8 | 40.3 | 139.6 | 194.0 |
| Read | 4 KiB | 32 | 39.4 | 162.2 | 205.8 |
| Write | 4 KiB | 8 | 35.2 | 149.5 | 208.9 |
| Write | 4 KiB | 32 | 47.7 | 175.5 | 223.0 |
| Read | 64 KiB | 8 | 471.0 | 1,193.5 | 1,509.6 |
| Write | 64 KiB | 8 | 334.3 | 600.3 | 1,165.5 |
| Read | 1 MiB | 8 | 1,876.2 | 1,616.0 | 2,128.9 |
| Write | 1 MiB | 8 | 1,416.9 | 1,464.8 | 1,521.6 |

The 4 KiB QD32 p99 was 1.09 ms for reads and 0.94 ms for writes, compared with 1.04 and 0.96 ms on Linux. The 1 MiB QD8 read result was lower in this run. This comparison uses one run per profile.

### Single I/O connection baseline

The earlier Linux runs requested two I/O queues. A 30-second-per-case native run with one requested I/O queue reported two controller queues in sysfs, one admin and one I/O. The Windows lab guests were powered off during the native run. The 4 KiB QD32 result was 490.2 MiB/s read and 512.5 MiB/s write. The eight-command Windows measurements correspond to 33.1% and 34.2% of this native sample. At 1 MiB QD32 they correspond to 84.3% read and 90.7% write. Results from the two native configurations are tracked independently.

A second one-I/O-queue run measured 469.4 MiB/s for 4 KiB QD32 reads. The two one-queue medians at QD32 were 479.8/506.0 MiB/s read/write at 4 KiB, 2,296.6/1,653.9 at 64 KiB, and 2,366.7/1,591.0 at 1 MiB. A subsequent run requesting two I/O queues reported three controller queues in sysfs and measured 224.5/224.8 MiB/s for 4 KiB QD32. These observed queue configurations provide separate references.

### Windows transport experiments

Reusing a WSK IRP at the same depth changed 64 KiB QD32 writes from 545.5 to 610.9 MiB/s and 4 KiB QD32 reads from 162.2 to 146.1 MiB/s in one matrix. The variant that also read ahead when receiving PDUs reached 1,921.4 MiB/s on 1 MiB QD8 reads, and its 64 KiB and most 1 MiB writes were slower than the reuse-only measurements. Both candidates passed the Windows and independent Linux CRC32C checks.

A separate Windows Performance Recorder sample of the reuse build at 64 KiB QD32 recorded 496.1 MiB/s. Context switches attributed 16.5 CPU seconds to .NET native image compilation over 19.4 seconds on the two-vCPU guest. Sampled driver CPU time was concentrated in memcpy. These observations guide subsequent profiling. The throughput comparison uses uninstrumented runs. [Microsoft Windows Performance Recorder](https://learn.microsoft.com/en-us/windows-hardware/test/wpt/wpr-command-line-options)

### Thirty-two-command pipeline

The same signed Windows binary ran at pipeline limits of 32 and 8 on one guest after .NET native image compilation finished. The 20-second cases shared the same one-job fio workload, normal process priority, VirtIO path and namespace. The driver reached 32 commands in a batch. The Windows and independent native Linux CRC32C checks passed after each run.

| QD32 workload | Windows depth 8 MiB/s | Windows depth 32 MiB/s | Native Linux one I/O queue MiB/s |
|---|---:|---:|---:|
| 4 KiB read | 165.2 | 200.5 | 490.2 |
| 4 KiB write | 174.8 | 227.7 | 512.5 |
| 64 KiB read | 1,199.8 | 1,214.6 | 2,288.1 |
| 64 KiB write | 609.0 | 620.6 | 1,638.3 |

At 4 KiB QD32 the larger pipeline improved reads by 21.4% and writes by 30.3%. Windows p99 changed from 1.090 to 1.036 ms for reads, and from 0.930 to 0.815 ms for writes. With one Linux I/O queue the respective p99 latencies were 0.473 and 0.477 ms.

### Adjacent-request merge experiment

One candidate merged compatible consecutive SRBs into larger NVMe commands on the standard queue. At 64 KiB QD32 Windows writes increased from 620.6 to 929.4 MiB/s. At 4 KiB QD32 reads increased from 200.5 to 265.2 MiB/s, and at 4 KiB QD8 writes changed from 163.3 to 112.9 MiB/s. The candidate passed independent Linux readback after the complete matrix. A separate 64 KiB Windows write capture counted 61 visible 64 KiB commands and 61 visible 1 MiB commands. The same sizes appeared in the R2T grants and host data headers. A subsequent 64 KiB verification job at application QD32 wrote and verified 32 MiB on Windows. Native Linux verified the same data.

A 30-second diagnostic with a single fio worker, random 4 KiB I/O at QD32 and 70% reads gave 47.6 MiB/s read and 20.4 MiB/s write on the Windows merge candidate. Native Linux with one I/O queue gave 290.9 MiB/s read and 125.1 MiB/s write on the same mixed workload.

The selective version merges small consecutive reads and consecutive writes that exceed the target's inline capacity. It measured 265.3 MiB/s for 4 KiB QD32 reads, 227.0 MiB/s for 4 KiB QD32 writes, and 950.8/968.5 MiB/s for 64 KiB writes at QD8/QD32. The 4 KiB QD1 read was 31.1 MiB/s, versus 37.0 for the unmerged 32-command build. Windows and native Linux both verified the final 32 MiB again. The Windows verification used 4 KiB at QD32.

On a clean Windows guest, the selective build started with `TracePipelineDepth=32` and no registry override. Adding a DWORD `nvmeofnd_pipelinedepth=8` lowered the live limit to eight. Removing that value restored 32 before the benchmark.

### Small mixed read/write batches

A separate build allowed small simple-tagged reads and writes in the same batch when their opposite-direction LBA ranges were disjoint. The aggregate data limit for a mixed batch was 32 KiB. It reached eight commands in a mixed batch. At the same 4 KiB, QD32, 70/30 random workload, Windows reached 89.5 MiB/s read and 38.4 MiB/s write. The aggregate increased from 68.0 to 127.9 MiB/s, or 30.8% of the native Linux sample.

Two concurrent fio jobs verified one prewritten 16 MiB region and randomly wrote and verified a separate 16 MiB region. Both finished with error zero. Native Linux then verified all 32 MiB in one read.

### Write transport

A pure-write candidate collected R2T headers already available in the receive buffer and sent their data together. It flushed the staged data before waiting for another header. The largest send was 983,400 bytes, which is fifteen 64 KiB data PDUs including their headers. The 64 KiB QD8/QD32 write cases measured 976.6/1,072.5 MiB/s against 600.2/620.6 on the unmerged 32-command build. The higher-depth 64 KiB reads were about 11% to 12% lower in that candidate run. Windows and native Linux verified the same 32 MiB at the end.

A separate A/B used identical Windows driver binaries and the same backing namespace through two TCP ports. The primary port advertised 16 KiB inline data. The alternate port advertised 64 KiB. At 64 KiB QD32, Windows writes measured 548.0 and 1,103.8 MiB/s respectively. The native Linux sample on the alternate port measured 1,976.6 MiB/s, so Windows reached 55.8% in that configuration. A capture on the alternate port showed 150 visible 64 KiB inline Write capsules. Each A/B run passed the independent Linux readback. To reproduce this on a dedicated target, set the test port's `param_inline_data_size` in configfs before linking the scratch subsystem and use the same port on both initiators. [Linux nvmet configfs port parameters](https://github.com/torvalds/linux/blob/master/drivers/nvme/target/configfs.c)

### Read batch size

A 4 MiB aggregate read-window experiment measured 1,322.4 MiB/s for 64 KiB QD32, up from 1,214.6. It also reduced 1 MiB read throughput at QD8 and QD32 by 12.6% and 10.3%. The integrated limit is 2 MiB for batches containing only reads of at most 64 KiB. With a 32-command queue, this gives the 64 KiB case the tested effective window. Larger reads use the 1 MiB aggregate limit.

### Extended data verification

The repeat-verification runner completed 95 rounds in 60.49 seconds using 64 KiB blocks and QD8 on Windows. Each round wrote and checked 32 MiB of CRC32C data. Native Linux then verified the final 32 MiB independently. The runner checks the scratch disk path and number before each round and writes progress to `fio-verify-rounds.jsonl`.

### Transport interruption

Resetting the test I/O socket while retaining the admin socket produced one Windows read error. The next fio read verified all 32 MiB. Resetting both sockets on the initial VirtIO build produced two consecutive read errors, and Linux logged that the old controller ID was unavailable. The tests used the isolated VirtIO addresses and the scratch namespace only.

The controller-recovery candidate opened a new admin and I/O queue after the Linux target rejected the stale controller ID. The in-flight application request failed and a subsequent 32 MiB read verified the original data. Driver diagnostics recorded one controller rebuild and two replacement TCP sockets. The miniport checks the configured endpoint, namespace geometry and Identify fields before adopting the new association.

The Linux scratch namespace reported all-zero NGUID and EUI-64 fields and supplied its UUID in the Identify Namespace Descriptor List. With UUID checking enabled, Windows verified 32 MiB previously written by native Linux. After both connections were reset, the first read failed and a subsequent read verified all 32 MiB. When the lab changed only the scratch UUID and reset the connections again, the rebuild returned `STATUS_WRONG_VOLUME` (`0xC0000012`) and the verification read failed. Restoring the original UUID permitted a new association and a successful full readback. [Linux nvmet namespace descriptors](https://github.com/torvalds/linux/blob/master/drivers/nvme/target/admin-cmd.c)

Two further controlled tests dropped the I/O socket's return traffic and then allowed part of a response before suppressing the rest. The driver's logs recorded completion after cancellation for the 10-second WSK send deadline and for the 30-second WSK receive deadline, respectively. After each filter was removed, fio verified all 32 MiB again. The receive case also triggered recovery from a rejected duplicate I/O queue. The transport reports failed requests to StorPort and opens fresh connections for later requests. [WSK receive completion and cancellation](https://learn.microsoft.com/en-us/windows-hardware/drivers/ddi/wsk/nc-wsk-pfn_wsk_receive)

### FUA and cache flush

A Windows SCSI pass-through test sent WRITE(10) with FUA, SYNCHRONIZE CACHE(10), and READ(10) on the last 4 KiB of the raw scratch disk. All commands succeeded, and readback matched all 4,096 bytes. A capture on the Windows VirtIO tap recorded one 4 KiB inline NVMe Write with FUA set and one NVMe Flush addressed to NSID 1. The RAM-backed fixture checks command forwarding and readback. [Microsoft SCSI pass-through documentation](https://learn.microsoft.com/en-us/windows-hardware/drivers/ddi/ntddscsi/ni-ntddscsi-ioctl_scsi_pass_through_direct)

## Windows kernel follow-up

The miniport can now fill its full 32-command window with small mixed requests when the target accepts a 4 KiB inline write. The previous 32 KiB aggregate limit capped this workload at eight commands. The mixed batch still requires simple queue tags and disjoint ranges between reads and writes. Targets with a smaller inline allowance retain the smaller window in the miniport. For mixed inline batches of more than eight commands, the transport receives available completion and data PDUs into a 16 KiB span. It validates each header and transfer range before copying the data. [Microsoft WskReceive documentation](https://learn.microsoft.com/en-us/windows-hardware/drivers/ddi/wsk/nc-wsk-pfn_wsk_receive)

On the same two-vCPU VirtIO guests and RAM-backed Linux target, fio 3.41 ran a single direct 4 KiB random workload with 70% reads, a 2-second ramp and 20 measured seconds per case. Each result is the median of two runs. The driver also measured a peak of 32 mixed commands.

| Depth | Previous aggregate MiB/s | Updated aggregate MiB/s | Previous read/write p99 ms | Updated read/write p99 ms |
|---|---:|---:|---:|---:|
| 1 | 35.65 | 36.00 | 0.184 / 0.169 | 0.178 / 0.166 |
| 8 | 144.61 | 146.44 | 0.387 / 0.387 | 0.381 / 0.383 |
| 32 | 122.96 | 198.50 | 1.647 / 1.638 | 1.051 / 1.055 |

Two native Linux runs used the same workload, durations and one NVMe I/O queue. At QD32 Linux measured 410.15 MiB/s aggregate with 0.510/0.512 ms read/write p99. The updated Windows build reached 48.4% of the native throughput and increased its own throughput by 61.4%.

Expanding the command window alone gave 193.08 MiB/s at QD32. Receiving ahead for every mixed batch gave 203.42 MiB/s at QD32 and 31.85/137.10 MiB/s at QD1/QD8. The selected condition keeps the direct receive path for short batches. A separate pair of 30-second 4 KiB sequential-read repetitions at QD8 measured 164.38 MiB/s and 0.352 ms p99 in the median. The previous two 30-second runs measured 164.01 MiB/s and 0.340 ms p99.

The selected test-signed SYS from `66c8a71356c7708e18fa461e6bdcb650a498bba7` passed all 18 sequential cases at 4 KiB, 64 KiB and 1 MiB. Windows verified 32 MiB after the sequential matrix and verified two separate 16 MiB regions during concurrent reads and writes. Native Linux independently checked the resulting 32 MiB after each of those Windows checks. Resetting both TCP connections failed the interrupted application read and rebuilt the controller. A fresh read verified all 32 MiB. FUA write, cache flush and 4 KiB byte-for-byte readback also passed. The SYS SHA-256 is `ef0a0ab535760ea413f06bfb5ff04bd2c02ce12940315dc3cdc373278e6cbf68`.

The local WDK build passed the TCP self-tests as both C and C++, with 63 checks in each run. The six local offline suites passed. GitHub Actions passed both jobs, and the hosted unsigned SYS has the same PE `.text` bytes as the SYS used in the VM. [Windows x64 build and protocol checks](https://github.com/Dingtaiqi/nvmeof-windows-nd/actions/runs/46093976807)

## Repeat the comparison

1. On a dedicated Linux target, run `sudo bash linux/nvmet_tcp_lab.sh start <lab-ip>`. This creates the writable scratch namespace on tmpfs. Test only on an isolated network.
2. For the native comparison, run `sudo bash linux/nvmet_tcp_bench.sh <lab-ip> <new-result-directory> 30 1 1` from the Linux initiator. This measures each case for 30 seconds with one fio job and one I/O queue. Keep its fio JSON, Identify output and kernel version.
3. Build the Windows x64 miniport using `src\driver\build_d2.cmd --unsigned --optimized` with WDK 10.0.26100.0. The manual GitHub Actions `ci` workflow can also build and upload an unsigned x64 SYS and INF when `build_nvmetcp` is enabled. It uses the Windows 2022 runner's SDK and a checksum-pinned WDK NuGet package. Use `tools\package_nvmetcp_test.ps1` and a local test-signing certificate to package the SYS, INF and CAT for the isolated Windows VM. [Microsoft WDK NuGet documentation](https://learn.microsoft.com/en-us/windows-hardware/drivers/install-the-wdk-using-nuget) [Microsoft driver test-signing documentation](https://learn.microsoft.com/en-us/windows-hardware/drivers/install/test-signing)
4. Before starting the device, use `tools\set_nvmetcp_target.ps1` to configure the IPv4 address, subsystem NQN and a stable host UUID. To use the lab target, supply the NQN `nqn.2026-11.dev.ree:nvmetcp-perf`.
5. Confirm the Windows scratch disk is raw, 512 MiB and named `NVMeoFND TCP REMOTE LUN`. If the Windows Server storage policy presents it offline and read-only, set those attributes to false for that disk. The standard path defaults to 32 concurrent commands and the controller's command limit capped at 1 MiB. Check `TracePipelineDepth` and `TraceChunkBytes` in `HKLM\Software\NVMeoFProbe`. DWORD values `nvmeofnd_pipelinedepth` and `nvmeofnd_chunkkb` provide live overrides.
6. On the Windows VM, run `tools\run_nvmetcp_bench.ps1 -Fio <fio.exe> -OutputDirectory <new-result-directory> -Seconds 30 -VerifyBlockSize 4k -VerifyQueueDepth 32` from an elevated shell at normal process priority. If launching through Task Scheduler, set priority 4. This runs the same case layout with `windowsaio`, saves fio JSON and verifies 32 MiB of scratch data. Keep the benchmark output, launcher priority and driver settings. The `-DiskSpd` option selects the x64 DiskSpd performance runner when reproducing the earlier DiskSpd runs. [Microsoft DiskSpd releases](https://github.com/microsoft/diskspd/releases)
7. Alternate runs on the two clients with the same namespace contents and host load. Run `python tools/compare_nvmetcp_bench.py --linux <fio-directory> --windows <windows-directory>` for throughput, IOPS and p99 latency per workload. Add `--windows-fio` for a Windows fio directory. Pass either directory flag again to aggregate several runs by median. Record the block size, effective queue depth, durability flags and number of client workers.
   Use `--block-size`, `--operation` or `--queue-depth` for a targeted subset recorded on both clients.
8. To compare multiple workers, pass the job count as the fourth argument to the Linux runner and add `-Jobs <count>` with `-Fio` on Windows. Both split the scratch namespace into equally sized regions and record group statistics. Queue depth in the CSV is per job.
   Pass `1` as the fifth argument to use one native I/O queue, matching the standard Windows transport. `connection.txt` records the requested queue count, target and the kernel's controller queue count when available. The sixth argument selects the TCP port.
9. For a short protocol trace, capture the isolated Ethernet tap with `tcpdump -i <tap> -s 1024 -w <capture.pcap> 'host <client-ip> and tcp port 4420'`. Run `python tools/observe_nvmetcp_pcap.py <capture.pcap> --client <client-ip> --target <lab-ip>`. The summary counts visible command, completion, R2T and H2CData headers at TCP payload boundaries and decodes Write FUA and Flush. Use `--sector-bytes 512` for a scratch namespace with 512-byte logical blocks.
10. For extended data verification, add `-VerifyMinutes <minutes>` with `-Fio` on Windows. Set `-VerifyQueueDepth 32` to exercise the deeper queue during verification. The writer changes fio's verification seed each round and checks the per-block seed along with CRC32C. Keep `fio-verify-rounds.jsonl` and the final `fio-verify.json`. Each successful round records the elapsed time, block size, queue depth, seed and actual bytes written and read. [fio verification options](https://fio.readthedocs.io/en/latest/fio_doc.html#i-o-verification)
11. To diagnose early enumeration on the test VM, run `wpr -addboot "<absolute-path-to-tools>\nvmetcp_boot_loader.wprp!NvmetcpLoaderBoot" -filemode` and reboot. Save the trace with `wpr -stopboot <output.etl>` and decode it with `xperf -i <output.etl> -o <output.csv> -a dumper`. Keep the device problem status and whether the remote disk enumerates. This profile captures system loader and thread events. [Windows Performance Recorder command-line options](https://learn.microsoft.com/en-us/windows-hardware/test/wpt/wpr-command-line-options)

The standard mode currently supports one namespace and IPv4 with no header or data digests. The scratch workflow reserves this target for performance and data-integrity checks. The original loopback target remains available when `TargetIPv4` is absent.
