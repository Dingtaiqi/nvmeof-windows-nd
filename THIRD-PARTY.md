# Third-party material

The project uses the following sources and SDK components.

| Material | Licence | How it is used |
|---|---|---|
| Linux kernel nvmet and nvme-cli | GPL-2.0-only | Peer for interop testing, run on a separate machine. Never compiled or linked here. |
| Microsoft NetworkDirect | MIT | F5 links the NetworkDirect SDK utility library (ndutil.lib). Binary distributions of F5 include the Microsoft copyright and MIT license. [Upstream license](https://github.com/microsoft/NetworkDirect/blob/master/LICENSE.txt) |
| NVMe and NVMe-oF specifications | NVM Express organisation terms | Read for wire formats. |

**GPL-2.0-only material is incompatible with what this repository ships** and stays reference-only.
