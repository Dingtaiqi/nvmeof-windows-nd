// SPDX-License-Identifier: Apache-2.0
// Byte stream for the test provider only. Each test QP owns a loopback socket.
// Synchronous at PASSIVE_LEVEL, with the IRP drained before freeing the MDL.
#pragma once
#define QA_PAYLOAD_MAX 65536u
typedef struct _QA_STREAM {
    WSK_REGISTRATION reg;
    WSK_CLIENT_NPI client;
    WSK_PROVIDER_NPI provider;
    BOOLEAN registered, captured;
    PWSK_SOCKET socket;
    PIRP irp;
    PMDL mdl;
    KEVENT done;
    UCHAR frame[64 + QA_PAYLOAD_MAX];
} QA_STREAM;

static NTSTATUS QaIoComplete(PDEVICE_OBJECT device, PIRP irp, PVOID ctx)
{
    UNREFERENCED_PARAMETER(device); UNREFERENCED_PARAMETER(irp);
    KeSetEvent((PKEVENT)ctx, IO_NO_INCREMENT, FALSE);
    return STATUS_MORE_PROCESSING_REQUIRED;
}
static VOID QaIoStart(QA_STREAM* s)
{
    KeClearEvent(&s->done);
    IoReuseIrp(s->irp, STATUS_UNSUCCESSFUL);
    IoSetCompletionRoutine(s->irp, QaIoComplete, &s->done, TRUE, TRUE, TRUE);
}
static NTSTATUS QaIoWait(QA_STREAM* s, NTSTATUS st, BOOLEAN closing)
{
    if (st != STATUS_PENDING) return st;
    LARGE_INTEGER t;
    t.QuadPart = -10000ll * 8000;
    if (KeWaitForSingleObject(&s->done, Executive, KernelMode, FALSE, closing ? NULL : &t) == STATUS_TIMEOUT) {
        IoCancelIrp(s->irp);
        KeWaitForSingleObject(&s->done, Executive, KernelMode, FALSE, NULL);
        // Cancellation may race a successful connect. Preserve a returned socket.
        if (!NT_SUCCESS(s->irp->IoStatus.Status)) return STATUS_IO_TIMEOUT;
    }
    return s->irp->IoStatus.Status;
}
static NTSTATUS QaStreamOpen(QA_STREAM* s, USHORT port)
{
    static const WSK_CLIENT_DISPATCH client = {MAKE_WSK_VERSION(1,0), 0, NULL};
    s->client.Dispatch = &client;
    KeInitializeEvent(&s->done, NotificationEvent, FALSE);
    s->irp = IoAllocateIrp(1, FALSE);
    if (!s->irp) return STATUS_INSUFFICIENT_RESOURCES;
    s->mdl = IoAllocateMdl(s->frame, sizeof(s->frame), FALSE, FALSE, NULL);
    if (!s->mdl) return STATUS_INSUFFICIENT_RESOURCES;
    MmBuildMdlForNonPagedPool(s->mdl);
    NTSTATUS st = WskRegister(&s->client, &s->reg);
    if (!NT_SUCCESS(st)) return st;
    s->registered = TRUE;
    st = WskCaptureProviderNPI(&s->reg, 2000, &s->provider);
    if (!NT_SUCCESS(st)) return st;
    s->captured = TRUE;
    SOCKADDR_IN local = {0}, remote = {0};
    local.sin_family = remote.sin_family = AF_INET;
    local.sin_addr.s_addr = remote.sin_addr.s_addr = RtlUlongByteSwap(INADDR_LOOPBACK);
    remote.sin_port = RtlUshortByteSwap(port);
    QaIoStart(s);
    st = s->provider.Dispatch->WskSocketConnect(s->provider.Client, SOCK_STREAM, IPPROTO_TCP,
            (PSOCKADDR)&local, (PSOCKADDR)&remote, 0, NULL, NULL, NULL, NULL, NULL, s->irp);
    st = QaIoWait(s, st, FALSE);
    if (NT_SUCCESS(st)) s->socket = (PWSK_SOCKET)s->irp->IoStatus.Information;
    return st;
}
static VOID QaStreamClose(QA_STREAM* s)
{
    if (!s) return;
    if (s->socket) {
        const WSK_PROVIDER_CONNECTION_DISPATCH* d = s->socket->Dispatch;
        QaIoStart(s);
        (void)QaIoWait(s, d->WskCloseSocket(s->socket, s->irp), TRUE);
    }
    if (s->captured) WskReleaseProviderNPI(&s->reg);
    if (s->registered) WskDeregister(&s->reg);
    if (s->mdl) IoFreeMdl(s->mdl);
    if (s->irp) IoFreeIrp(s->irp);
    ExFreePoolWithTag(s, QA_TAG);
}
static NTSTATUS QaTransfer(QA_STREAM* s, ULONG len, BOOLEAN send)
{
    const WSK_PROVIDER_CONNECTION_DISPATCH* d = s->socket->Dispatch;
    WSK_BUF b = {s->mdl, 0, len};
    while (b.Length) {
        QaIoStart(s);
        NTSTATUS st = send ? d->WskSend(s->socket, &b, WSK_FLAG_NODELAY, s->irp)
                           : d->WskReceive(s->socket, &b, 0, s->irp);
        st = QaIoWait(s, st, FALSE);
        if (!NT_SUCCESS(st)) return st;
        ULONG_PTR n = s->irp->IoStatus.Information;
        if (!n || n > b.Length) return STATUS_CONNECTION_DISCONNECTED;
        b.Offset += (ULONG)n;
        b.Length -= n;
    }
    return STATUS_SUCCESS;
}
static NTSTATUS QaPeerSend(QA_QP* q, const UCHAR* sqe, UCHAR* cqe)
{
    QA_STREAM* s = q->stream;
    ULONG bytes = nvmeof_rd32(sqe + 32) & 0xffffff;
    BOOLEAN input = (q->qid && (sqe[0] == NVMEOF_OPC_WRITE || sqe[0] == NVMEOF_OPC_DSM)) ||
                    (sqe[0] == NVMEOF_OPC_FABRICS && sqe[4] == NVMEOF_FCTYPE_CONNECT);
    if (bytes > QA_PAYLOAD_MAX || sqe[39] != 0x40) return STATUS_INVALID_PARAMETER;
    PUCHAR data = NULL;
    if (bytes) {
        data = QaResolve(q->pd, nvmeof_rd32(sqe + 35), nvmeof_rd64(sqe + 24), bytes,
                         input ? NDK_MR_FLAG_ALLOW_REMOTE_READ : NDK_MR_FLAG_ALLOW_REMOTE_WRITE);
        if (!data) return STATUS_INVALID_PARAMETER;
    }
    RtlCopyMemory(s->frame, sqe, 64);
    // Replace the validated local VA/key with placeholders on the test stream.
    nvmeof_sgl_set_keyed((nvmeof_sgl*)(s->frame + 24), 0, bytes, 0);
    if (input && bytes) RtlCopyMemory(s->frame + 64, data, bytes);
    NTSTATUS st = QaTransfer(s, 64 + (input ? bytes : 0), TRUE);
    if (!NT_SUCCESS(st)) return st;
    st = QaTransfer(s, 16, FALSE);
    if (!NT_SUCCESS(st)) return st;
    RtlCopyMemory(cqe, s->frame, 16);
    if (bytes && !input && !(nvmeof_rd16(cqe + 14) >> 1)) {
        st = QaTransfer(s, bytes, FALSE);
        if (NT_SUCCESS(st)) RtlCopyMemory(data, s->frame, bytes);
    }
    return st;
}
