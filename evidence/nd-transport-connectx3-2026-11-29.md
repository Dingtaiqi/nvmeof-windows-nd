# Rust NetworkDirect transport on a two-port ConnectX-3 Pro

On November 29, 2026, two processes on one Windows workstation exchanged registered-memory Send/Receive messages over the cabled ports of an HP 544+FLR-QSFP ConnectX-3 Pro. Each endpoint bound its own IPv4 address. The test harness read Windows RDMA Activity counters separately for both interfaces. This topology shares the workstation’s CPU and memory. The Windows-to-Linux kernel storage path and physical USB4 require separate measurements. [Commands and measurement definitions](../TESTING.md#rust-networkdirect-transport)

## Adapter inventory

A C client compiled against Microsoft NetworkDirect 2.0.1 and the Rust CLI reported identical values for all 22 adapter fields at all four addresses. Two addresses were IPv4 and two were link-local IPv6 with interface scopes. All four reported the same adapter ID. A separate x64 C/Rust check compared 227 SDK sizes, alignments, offsets, COM slots, IIDs and constants. A Windows machine without an NDv2 address returned an empty list. [SDK cross-check](../tests/nd-transport/check_sdk_abi.py) · [Independent C inventory](../tests/nd-transport/sdk_inventory.c)

| Advertised capability | Value |
| --- | ---: |
| Vendor ID / device ID | 0x02c9 / 0x1007 |
| Maximum transfer length | 1,073,741,824 bytes |
| Maximum receive / initiator queue depth | 16,351 / 16,351 |
| Maximum completion queue depth | 4,194,303 |
| Maximum receive / initiator / read SGEs | 32 / 32 / 32 |
| Inbound / outbound read credits | 16 / 128 |
| Maximum inline data | 896 bytes |
| Maximum registration / window size | 18,446,744,073,709,551,615 bytes each |
| Adapter flags | 0x00010009 |

These are values returned by `IND2Adapter::Query`. The Rust benchmark allocates only the bounded region required for its send and receive slots. Six runs of the WinOF vendor utilities exited successfully, but one interface’s RDMA counters stayed at zero in all six. The vendor client selects its own source, so those figures were excluded from the two-port comparison.

## Error handling and storage regression

- A listener with a 550 ms deadline returned an error when no client arrived. Different iteration counts produced a handshake error. After the test ended its own client, the server returned a cancelled receive. The failed processes emitted no benchmark results. A new pair reused the same address and port and verified 257 messages of 64 KiB.
- Both F5 builds used the Rust registration-size check. With four I/O queues, the default file backend and the Rust file backend each wrote and read back 134,217,728 bytes. The source, backing file and readback had SHA-256 `f6a7532d980de96fee30d3882a5316fff51b7880961100d99f3c5ecd4c7c5837`. Both ports recorded bidirectional traffic for each write and read.
- An independent C caller exercised the F5 registration guard with a limit of 16 GiB plus 123 bytes. It accepted the exact limit, rejected one byte more, and allowed F5 to try Register after a failed or short Query. [SDK C regression](../tests/nd-transport/f5_registration.c)
- On a machine without an RNIC, a private SDK test double exercised synchronous and pending operations. Short receives, changed DATA bytes, failed completions and mismatched settings caused both benchmark processes to exit with errors. Fresh processes completed a subsequent transfer. Software timing is excluded from the hardware results.
- The real SDK completed 1,024 inventory cycles in one process on the machine without an NDv2 address. Its handle count stayed at 77 after each cycle. An instrumented SDK test double gave each open adapter a real Windows event handle. Across 2,048 cycles with two successful opens per cycle the count stayed at 69. Across 2,048 cycles returning a query error it stayed at 63.
- A software provider advertising a 64 MiB registration ceiling accepted a 512 KiB message at depth 64 and rejected 512 KiB plus one byte at the same depth. The extra byte requires another page in each slot. One hundred additional client/server sessions and ten expected failure cases exercised sizes around page boundaries, queue depths through 64, and reconnects with fresh processes.
- Both F5 file backends passed the 2 MiB and 64 MiB namespace regressions, including FUA, bounded deallocation, Write Zeroes, Flush, readback and invalid-LBA handling. The unsigned x64 TCP, native RDMA and NDK test miniports also built with WDK 10.0.26100.0. [Storage regression](../tests/ndk/test_windows_peer.py)
