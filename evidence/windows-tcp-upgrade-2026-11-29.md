# NVMe/TCP 1.0.3.1 workstation upgrade

The TCP StorPort package uses the existing `root\nvmeofndi2` hardware ID and `nvmeofnd2` service. On the affected workstation the installed INF reported 1.0.0.0. Two pre-update dumps contained an integer divide exception at offset `0x5cdf` in the loaded SYS. Inspection of that exact image links the failing division to publication of `nvmeofnd_phCmd_us`. Workers shared the sample count and reset it after publishing. The installed SYS differed from the one in the published driver-store package. Both were backed up separately.

Each worker in 1.0.3.1 owns its 64-sample window and calculates both averages before publishing. Concurrent formatting and publication also share an interlocked guard for the miniport's diagnostic text buffer. Duplicate legacy adapter instances contend for ownership of the one loopback namespace. The owner releases its claim after draining the engine and closing its connections. Standard TCP keeps its existing discovery path. The package also includes the virtual StorPort teardown fixes in [the 1.0.3.0 validation](windows-kernel-parity-2026-11-29.md).

| Component | SHA-256 |
|---|---|
| Previously installed SYS | `fec3c8ba35efd2eae22cb2a4cc930fea23ef43df211276037281b7614070cec8` |
| SYS in previously published package | `058cf4aaabaf7f72aa0b93c23f3d5eea31a97fcc4aab38e5ab463a9ec0da4fa3` |
| Test-signed 1.0.3.1 SYS | `6058e1a01c0d47e6c92b9c04ed299d7f6824d07a1c7d65005c8ebd264eb21583` |
| Legacy target executable used by the workstation and test guest | `1a63a145ebd5f0c8ac043c1566f02fd406e59ff4efc7813a24f4da97cfc87b53` |

## Isolated upgrade

A Windows Server 2025 guest ran the workstation's target executable on `127.0.0.1:4421`. A new 256 MiB image contained GPT, NTFS and a known 128 KiB file. Windows accepted the update as a deferred driver set. The bound INF still reported 1.0.0.0 before reboot and reported 1.0.3.1 after reboot. The installed SYS matched the signed candidate. [Windows deferred installation semantics](https://learn.microsoft.com/en-us/windows/win32/api/newdev/nf-newdev-diinstalldriverw)

With eight TCP connections and a pipeline depth of one, a five-second DiskSpd workload issued 82,083 mixed 4 KiB operations on a disposable file. The queue and command timing counters published averages. The seeded file retained SHA-256 `824bdd63a4182a5fa315e07cd9df4f135bcd420a1ae9c646e2cacaaced123d82`. An additional file flushed through NTFS had SHA-256 `d52d40c6cdea25ce7e248a95be82e9ef813cb674bf4cfa7ea6cf5f363c4a4681`.

With two legacy root devices, Windows enumerated one mapped disk. One subsequent shutdown with the local file target and test volume online did not finish in the observation window and the disposable VM was reset. Both files verified afterward. A separate normal restart succeeded after taking the test disk offline and stopping the local target. The same disk GUID, partition GUID, drive letter and both file digests returned after bringing the disk online. The VM reported zero bugcheck events in the verification boot.

## Physical upgrade

The Windows 11 workstation had two PnP root instances and one 256 MiB NTFS disk backed by the legacy target. Its original 256 MiB image was backed up locally and compared by SHA-256. The new package was staged with deferred installation. The mapped disk was taken offline, its target stopped, and Windows restarted normally once. The boot recovery task was temporarily paused during the swap and returned to its original enabled state after verification.

Both root instances then bound to 1.0.3.1 with problem code 0. The TCP service was running and the active SYS on disk matched the signed candidate. Windows presented one mapped disk with the original GPT and partition GUIDs and restored the original NTFS volume at `Z:`. A 1 MiB pre-existing file read through the mapped disk matched a separate read from its NTFS data extent in the pre-upgrade backup, SHA-256 `172c15dc2e12b50e523d8e657cbe7fbb11c1053252bbf1e1431077d57d8128fd`. No kernel power-loss or bugcheck events followed the new Windows startup record during acceptance.
