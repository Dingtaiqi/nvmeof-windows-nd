# Third-party material

The project uses the following sources and SDK components.

| Material | Licence | How it is used |
|---|---|---|
| Linux kernel nvmet and nvme-cli | GPL-2.0-only | Peer for interop testing, run on a separate machine. Never compiled or linked here. |
| Linux NVMe reference headers | GPL-2.0 (upstream SPDX identifiers) | The constants check reads these headers as reference data. [NVMe](ref/linux_nvme.h) · [NVMe/RDMA](ref/linux_nvme_rdma.h) · [Comparison script](src/run_xref.ps1) |
| Microsoft NetworkDirect | MIT | F5 links the NetworkDirect SDK utility library (ndutil.lib). Binary distributions of F5 include the Microsoft copyright and MIT license. [Upstream license](https://github.com/microsoft/NetworkDirect/blob/master/LICENSE.txt) |
| NVMe and NVMe-oF specifications | NVM Express organisation terms | Read for wire formats. |
