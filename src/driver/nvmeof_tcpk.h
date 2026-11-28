/* SPDX-FileCopyrightText: 2026 Dingtaiqi
 * SPDX-License-Identifier: Apache-2.0
 *
 * nvmeof_tcpk.h - the public face of the kernel NVMe/TCP transport client.
 *
 * Opens legacy connections or the admin and I/O queues of a standard
 * controller. TCP framing, buffers and IRPs live in nvmeof_tcpk.c.
 *
 * The caller owns WSK registration.  This file never calls WskRegister,
 * WskCaptureProviderNPI or WskReleaseProviderNPI: those belong to whoever owns
 * the driver's lifetime (src/driver/nvmeofk.c shows the pattern that is proven
 * on this machine), and the captured WSK_PROVIDER_NPI is handed to NvtcpOpen.
 *
 * Calling contract, in the order the traps appear:
 *
 *   - Run the blocking transport calls at PASSIVE_LEVEL. An open returns a
 *     connection on success and a failure status otherwise.
 *   - NvtcpCommand / NvtcpIdentify: ONE command at a time per connection.  A
 *     second concurrent caller on the same connection gets STATUS_DEVICE_BUSY
 *     rather than corrupting the shared capsule buffer. Up to 1 MiB may move
 *     per command, in one direction. Identify always transfers 4096 bytes.
 *   - On any NTSTATUS failure the NVMe status in *status is meaningless
 *     (0xFF).  On success it is the completion's status code: 0 = success.
 *   - NvtcpClose is idempotent: a second call finds nothing and returns success.
 *     It refuses (STATUS_DEVICE_BUSY) while a command is in flight on that
 *     connection.  It never waits forever.
 *   - On unload, close every connection BEFORE releasing the provider NPI: a
 *     socket whose provider has gone is a socket that cannot be closed.
 *
 * An IRP still owned by WSK after a timeout poisons the connection. The driver
 * retains the connection because the timed-out WSK request still owns its IRP,
 * and wsk.h forbids closing a socket while a WSK call has not returned control.
 * NvtcpClose on a poisoned connection returns success and releases nothing.
 */

#ifndef NVMEOF_TCPK_H
#define NVMEOF_TCPK_H

#include <ntddk.h>

/* The provider dispatch tables embed an anonymous WSK_PROVIDER_BASIC_DISPATCH
 * member; /W4 calls that a nonstandard extension at its definition site. */
#pragma warning(push)
#pragma warning(disable: 4201)
#pragma warning(disable: 4324)
#include <wsk.h>
#pragma warning(pop)

/* Identify data size and the legacy in-capsule data ceiling. */
#define NVMEOF_TCPK_MAX_DATA        4096u
#define NVMEOF_TCPK_NQN_BYTES       256u
/* The I/O queue needs a new admin association. The failed command stays failed. */
#define NVMEOF_TCPK_CONTROLLER_LOST STATUS_DEVICE_NOT_CONNECTED

typedef struct _NVTCPK_TARGET {
    ULONG  ipv4NetworkOrder;
    USHORT port;
    UCHAR  hostId[16];
    CHAR   subsystemNqn[NVMEOF_TCPK_NQN_BYTES];
    CHAR   hostNqn[NVMEOF_TCPK_NQN_BYTES];
} NVTCPK_TARGET;

/* The NVMe opcodes and Identify CNS values a caller needs, so the miniport does
 * not hand-copy magic numbers.  Same values the user-mode stack uses. */
#define NVMEOF_TCPK_OPC_FLUSH       0x00u
#define NVMEOF_TCPK_OPC_WRITE       0x01u
#define NVMEOF_TCPK_OPC_READ        0x02u
#define NVMEOF_TCPK_OPC_IDENTIFY    0x06u

#define NVMEOF_TCPK_CNS_NAMESPACE   0x00u
#define NVMEOF_TCPK_CNS_CONTROLLER  0x01u

/* Open a TCP connection to ip:port and do the ICReq/ICResp handshake.
 * ipv4NetworkOrder is the address in network byte order (the same value a
 * registry REG_DWORD holds in nvmeofk.c); port is HOST order (4420, not 0x4211).
 * Returns STATUS_SUCCESS and fills *conn on success. */
NTSTATUS NvtcpOpen(_In_ WSK_REGISTRATION* reg, _In_ WSK_PROVIDER_NPI* provider,
                   _In_ ULONG ipv4NetworkOrder, _In_ USHORT port,
                   _Out_ PVOID* conn);

/* QID 0 creates and enables a controller and returns its ID in *controllerId.
 * I/O queues take that ID as input. Keep the admin connection open until the
 * I/O queues are closed. Call from PASSIVE_LEVEL.
 */
NTSTATUS NvtcpOpenStandard(_In_ WSK_REGISTRATION* reg, _In_ WSK_PROVIDER_NPI* provider,
                           _In_ const NVTCPK_TARGET* target, _In_ USHORT qid,
                           _Inout_ USHORT* controllerId, _In_ ULONG inlineLimit,
                           _Out_ PVOID* conn);

/* Close the connection and release everything it owns.  Safe to call twice, and
 * safe to call on a NULL pointer. Bounded by a timeout. */
NTSTATUS NvtcpClose(_In_ PVOID conn);

/* One NVMe command. inData/outData may be NULL and must not both be given.
 * Fills *status with the NVMe status code (0 = success). */
NTSTATUS NvtcpCommand(_In_ PVOID conn, _In_ UINT8 opcode, _In_ UINT32 nsid,
                      _In_ UINT32 cdw10, _In_ UINT32 cdw12,
                      _In_reads_bytes_opt_(inBytes) PVOID inData, _In_ ULONG inBytes,
                      _Out_writes_bytes_opt_(outBytes) PVOID outData, _In_ ULONG outBytes,
                      _Out_ UINT8* status);

/* Synchronous identify: 4096 bytes of controller (cns = 1, nsid = 0) or namespace
 * (cns = 0, nsid = 1) data.  Returns a translated NTSTATUS: a non-zero NVMe
 * status becomes STATUS_IO_DEVICE_ERROR and is logged with the status code.
 * For the namespace descriptor list, Invalid Field returns STATUS_NOT_SUPPORTED. */
NTSTATUS NvtcpIdentify(_In_ PVOID conn, _In_ UINT8 cns, _In_ UINT32 nsid,
                       _Out_writes_bytes_(4096) PVOID out4096);

/* Batch submission. Standard I/O queues match responses by CID and cap mixed
 * reads and writes to a small aggregate transfer. A completed entry stays done
 * if a later entry fails. A standard queue can reconnect before a new batch.
 */
#define NVMEOF_TCPK_LEGACY_BATCH_MAX 8u
#define NVMEOF_TCPK_BATCH_MAX       32u
#define NVMEOF_TCPK_MIXED_BYTES     32768u
#define NVMEOF_TCPK_MIXED_INLINE_BYTES (NVMEOF_TCPK_BATCH_MAX * 4096u)

typedef struct _NVTCPK_CMD {
    UINT8   opcode;
    UINT32  nsid;
    UINT32  cdw10;
    UINT32  cdw12;
    PVOID   inData;
    ULONG   inBytes;
    PVOID   outData;
    ULONG   outBytes;
    USHORT  cid;        /* filled in by the transport */
    UINT8   status;     /* NVMe status of the completion, 0 = success */
    ULONG   dataLen;    /* bytes the completion carried into outData */
    BOOLEAN done;       /* transport-internal */
} NVTCPK_CMD, *PNVTCPK_CMD;

NTSTATUS NvtcpkBatch(_In_ PVOID conn, _Inout_updates_(count) NVTCPK_CMD* cmds,
                     _In_ ULONG count);

#endif /* NVMEOF_TCPK_H */
