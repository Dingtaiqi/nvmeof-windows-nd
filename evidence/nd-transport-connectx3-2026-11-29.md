# Rust NetworkDirect transport on a two-port ConnectX-3 Pro

On November 29, 2026, two processes on one Windows workstation exchanged registered-memory Send/Receive messages over the cabled ports of an HP 544+FLR-QSFP ConnectX-3 Pro. Each endpoint bound its own IPv4 address. The test harness read Windows RDMA Activity counters separately for both interfaces. This topology shares the workstation’s CPU and memory. The Windows-to-Linux kernel storage path and physical USB4 require separate measurements. [Commands and measurement definitions](../TESTING.md#rust-networkdirect-transport)

## Adapter inventory

A C client compiled against Microsoft NetworkDirect 2.0.1 and the Rust CLI reported identical values for all 22 adapter fields at all four addresses. Two addresses were IPv4 and two were link-local IPv6 with interface scopes. All four reported the same adapter ID. A separate x64 C/Rust check compared 227 SDK sizes, alignments, offsets, COM slots, IIDs and constants. A Windows machine without an NDv2 address returned an empty list. [SDK cross-check](../tests/nd-transport/check_sdk_abi.py) · [Independent C inventory](../tests/nd-transport/sdk_inventory.c)

| Advertised capability | Value |
| --- | ---: |
| Adapter information version | 0x00020000 |
| Vendor ID / device ID | 0x02c9 / 0x1007 |
| Maximum transfer length | 1,073,741,824 bytes |
| Maximum receive / initiator queue depth | 16,351 / 16,351 |
| Maximum shared receive queue depth | 16,383 |
| Maximum completion queue depth | 4,194,303 |
| Maximum receive / initiator / read SGEs | 32 / 32 / 32 |
| Inbound / outbound read credits | 16 / 128 |
| Maximum inline data | 896 bytes |
| Inline / large request thresholds | 172 / 65,536 bytes |
| Maximum caller / callee private connection data | 56 / 148 bytes |
| Maximum registration / window size | 18,446,744,073,709,551,615 bytes each |
| Adapter flags | 0x00010009 |

These are values returned by `IND2Adapter::Query`. The Rust benchmark allocates only the bounded region required for its send and receive slots. Six runs of the WinOF vendor utilities exited successfully, but one interface’s RDMA counters stayed at zero in all six. The vendor client selects its own source, so those figures were excluded from the two-port comparison.

## Transport measurements

The endurance run completed 490 independent client/server sessions in 6,064 seconds. Each session created its own queue pair and registered memory. The runner alternated the bound ports and checked both processes. It verified 3,304,861 measured DATA messages totaling 94,975,541,032 bytes (88.45 GiB), excluding warm-up, control messages and latency replies. For every session, the transmit and receive counters in the DATA direction covered the measured byte count. The intermediate 82-session build is excluded from these totals. [Per-session measurements and port counters](nd-transport-connectx3-2026-11-29.csv)

Latency values are medians of session p50 and p99 values. Throughput is the median of session rates in decimal GB/s. Each session used 17 warm-up messages. To repeat a CSV row with the linked two-port runner, map `mode`, `message_bytes`, `depth`, `verified` and `warmup` to `-Mode`, `-Size`, `-Depth`, `-Iterations` and `-Warmup`. Use `server_port` to select the receiving interface and give each run a new output directory.

| Message size | Depth | Runs | Median full RTT p50 (µs) | Median full RTT p99 (µs) |
| --- | ---: | ---: | ---: | ---: |
| 64 B | 1 | 41 | 21.50 | 40.30 |
| 4 KiB | 1 | 41 | 40.20 | 62.50 |
| 64 KiB | 1 | 41 | 80.90 | 117.60 |
| 1 MiB | 1 | 41 | 794.80 | 1055.50 |

| Message size | Depth | Runs | Median DATA throughput (GB/s) | Session p10–p90 (GB/s) |
| --- | ---: | ---: | ---: | ---: |
| 4 KiB | 1 | 41 | 0.127 | 0.125–0.128 |
| 4 KiB | 16 | 41 | 1.206 | 1.179–1.221 |
| 64 KiB | 4 | 41 | 2.134 | 2.095–2.168 |
| 64 KiB | 16 | 41 | 2.705 | 2.627–2.738 |
| 1 MiB | 4 | 41 | 2.714 | 2.584–2.777 |
| 1 MiB | 16 | 41 | 2.331 | 2.170–2.470 |
| 97 B | 3 | 40 | 0.009 | 0.009–0.010 |
| 4 KiB | 64 | 40 | 2.011 | 1.943–2.043 |

The following two workloads are also grouped by the receiving interface. Each row uses only sessions in that physical direction.

| Server interface | 64 B full RTT p50 (µs) | 64 KiB, depth 16 (GB/s) |
| --- | ---: | ---: |
| #5 | 21.50 | 2.702 |
| #6 | 21.50 | 2.708 |

A separate single-connection run transferred 274,881,052,672 DATA bytes (256.003 GiB) in 101.06 s at 2.720 GB/s. The receiver verified all 262,147 messages. Both endpoints reused their registered slots throughout the run.

### Paired throughput comparison

Five pairs per size used depth 16. Each pair used identical addresses, size, warm-up and iteration count. Successive rounds alternated endpoint direction and build order. The previous build returned a full-size acknowledgment per window. The reviewed build uses 64-byte acknowledgments, reuses completion storage and omits per-window timing in throughput mode. The table reports medians across the five runs of each build. The return counter includes provider traffic.

| DATA size | Previous GB/s | Reviewed GB/s | Previous server TX (bytes/run) | Reviewed server TX (bytes/run) |
| --- | ---: | ---: | ---: | ---: |
| 4 KiB | 1.018 | 1.199 | 10,528,690 | 1,967,580 |
| 64 KiB | 2.487 | 2.696 | 35,840,610 | 493,220 |
| 1 MiB | 2.295 | 2.707 | 40,648,410 | 111,920 |

### Build identification

- Earlier comparison executable SHA-256 `e68f9a9ff6fd230f8bbf983586a35931e4040e4ed827cc22f993933fa9db42ad`.
- Endurance and reviewed comparison executable SHA-256 `2472955d3f2cd282c84c096803b535059c60f188549e9845288213c002f7eefb`.
- Rebuild from implementation commit `ad11d9536821` SHA-256 `5036d0db9384097c23faece718ba4385c53e815b63e2126bf6e9443a859efa7f`. It verified all 12 workload shapes again, including reverse bindings, 97-byte messages and queue depth 64. Its PE `.text` section had the same SHA-256 as the endurance build, `a739017f2e2ff73bcedc6b0e6d889fd79ed93b8aa8f81189a219a01eb5926c1d`.
- Full endurance JSONL SHA-256 `d048c88cc3b8b15624f31d35a3c31b2732c34724052f5a8a63be677390459ae8`. The captured chunks reproduced this hash before the CSV was written.

During a separate recovery run the receiver’s physical counter had advanced by 150,615,740 bytes before the runner ended the client. The server returned an error and a new pair verified all 257 messages on the same port. The final executable then repeated the full recovery suite twice on one port. The receiver had counted 72,333,460 and 66,613,360 bytes at the two interruptions. Both reconnects verified 257 messages.

The final Rust STag diagnostic reported the same window and read limits on all four hardware addresses. F4 used the shared Rust check for a two-port pipeline run at 32 KiB per command and eight rounds. Its initiator and target both reported zero failures. Both F5 file backends then repeated the four-queue 128 MiB write, backing-file verification and readback with the hashes recorded below.

## Error handling and storage regression

- A listener with a 550 ms deadline returned an error when no client arrived. Different iteration counts produced a handshake error. After the test ended its own client, the server returned a cancelled receive. The failed processes emitted no benchmark results. A new pair reused the same address and port and verified 257 messages of 64 KiB.
- In the first post-endurance recovery check, the test took its initial Windows performance-counter reading between starting the listener and launching the client. The listener reached its five-second deadline before accepting the connection. The runner now takes that reading first and gives both peers 15 seconds for connection operations in the interruption case. The repeated check observed traffic before ending the client and passed the same-port reconnect.
- Both F5 builds used the Rust registration-size check. With four I/O queues, the default file backend and the Rust file backend each wrote and read back 134,217,728 bytes. The source, backing file and readback had SHA-256 `f6a7532d980de96fee30d3882a5316fff51b7880961100d99f3c5ecd4c7c5837`. Both ports recorded bidirectional traffic for each write and read.
- An independent C caller exercised the F5 registration guard with a limit of 16 GiB plus 123 bytes. It accepted the exact limit, rejected one byte more, and allowed F5 to try Register after a failed or short Query. [SDK C regression](../tests/nd-transport/f5_registration.c)
- On a machine without an RNIC, a private SDK test double exercised synchronous and pending operations. Short receives, changed DATA bytes, failed completions and mismatched settings caused both benchmark processes to exit with errors. Fresh processes completed a subsequent transfer. Software timing is excluded from the hardware results.
- The real SDK completed 1,024 inventory cycles in one process on the machine without an NDv2 address. Its handle count stayed at 77 after each cycle. An instrumented SDK test double gave each open adapter a real Windows event handle. Across 2,048 cycles with two successful opens per cycle the count stayed at 69. Across 2,048 cycles returning a query error it stayed at 63.
- A software provider advertising a 64 MiB registration ceiling accepted a 512 KiB message at depth 64 and rejected 512 KiB plus one byte at the same depth. The extra byte requires another page in each slot. One hundred additional client/server sessions and ten expected failure cases exercised sizes around page boundaries, queue depths through 64, and reconnects with fresh processes.
- The software provider also completed the maximum iteration count. Both endpoints verified one million 64-byte latency exchanges, then one million measured throughput messages at depth 64 after one million warm-up messages. Passing 1,000,001 for either iterations or warm-up returned exit code 2.
- Both F5 file backends passed the 2 MiB and 64 MiB namespace regressions, including FUA, bounded deallocation, Write Zeroes, Flush, readback and invalid-LBA handling. The unsigned x64 TCP, native RDMA and NDK test miniports also built with WDK 10.0.26100.0. [Storage regression](../tests/ndk/test_windows_peer.py)
