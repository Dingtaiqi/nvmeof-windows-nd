# Third-party material

The project uses the following sources and SDK components.

| Material | Licence | How it is used |
|---|---|---|
| Linux kernel nvmet and nvme-cli | GPL-2.0-only | Peer for interop testing, run on a separate machine. Never compiled or linked here. |
| Linux NVMe reference headers | GPL-2.0 (upstream SPDX identifiers) | The constants check reads these headers as reference data. [NVMe](ref/linux_nvme.h) · [NVMe/RDMA](ref/linux_nvme_rdma.h) · [Comparison script](src/run_xref.ps1) |
| Microsoft NetworkDirect | MIT | F5 and the Rust NDv2 CLI link the SDK utility library (`ndutil.lib`). The Rust ABI declarations follow the SDK headers. [Included Microsoft notice](licenses/nd-transport.txt) · [Upstream license](https://github.com/microsoft/NetworkDirect/blob/master/LICENSE.txt) |
| Rust CLI JSON dependencies | serde_json, serde_core and itoa use MIT or Apache-2.0. memchr uses the Unlicense or MIT. zmij uses MIT. | Serialize probe and benchmark results. The notice file contains the MIT texts shipped with the locked runtime dependencies. [Notices for distribution](licenses/nd-transport.txt) · [Lockfile](rust/nd-transport/Cargo.lock) |
| NVMe and NVMe-oF specifications | NVM Express organisation terms | Read for wire formats. |
