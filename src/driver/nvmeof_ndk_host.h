// SPDX-License-Identifier: Apache-2.0
// One worker owns each queue at PASSIVE_LEVEL. Provider callbacks only publish
// completions and wake the worker. All memory visible to the RNIC is queue-owned.
#pragma once
#include <ndkpi.h>
#include <wskndk.h>
#include "../nvmeof_rdma_host.h"
#include "nvmeof_ndk_cq.h"

#define RDHOST_BYTES 65536u
#define RDHOST_DEPTH 16u
#define RDHOST_DEADLINE_MS 15000u
#define RDHOST_TAG 'HdfN'
typedef struct {
    KEVENT event;
    NTSTATUS status;
    NDK_OBJECT_HEADER* object;
} RDHOST_REQUEST;

typedef struct {
    PUCHAR buffer;
    PMDL mdl;
    NDK_MR* mr;
    UINT32 localKey, remoteKey;
} RDHOST_REGION;

typedef struct {
    WSK_PROVIDER_NPI* provider;
    WSK_PROVIDER_NDK_DISPATCH dispatch;
    NDK_ADAPTER* adapter;
    NDK_PD* pd;
    NDK_CQ* cq;
    NDK_QP* qp;
    NDK_CONNECTOR* connector;
    RDHOST_REQUEST request;
    RDHOST_REGION control, toTarget, fromTarget;
    KEVENT wake;
    volatile LONG error;
    NVMEOFK_RESULTS completions;
    USHORT qid, cid, ioDepth;
    ULONGLONG lastHeartbeat;
    NTSTATUS lastStatus;
    USHORT nvmeStatus;
    UCHAR peerData[1024];
} RDHOST_QUEUE;

static uint64_t RdHostNow(void* unused)
{
    UNREFERENCED_PARAMETER(unused);
    return KeQueryInterruptTime() / 10000;
}

static void RdHostDelay(void* unused, unsigned ms)
{
    LARGE_INTEGER t;
    UNREFERENCED_PARAMETER(unused);
    t.QuadPart = -(LONGLONG)ms * 10000;
    KeDelayExecutionThread(KernelMode, FALSE, &t);
}

static VOID RdHostCreated(PVOID ctx, NTSTATUS status, NDK_OBJECT_HEADER* obj)
{
    RDHOST_REQUEST* r = ctx;
    r->object = obj;
    r->status = status;
    KeSetEvent(&r->event, IO_NO_INCREMENT, FALSE);
}

static VOID RdHostCompleted(PVOID ctx, NTSTATUS status)
{
    RdHostCreated(ctx, status, NULL);
}

static VOID RdHostClosed(PVOID ctx)
{
    KeSetEvent((PKEVENT)ctx, IO_NO_INCREMENT, FALSE);
}

static VOID RdHostCloseObject(NDK_OBJECT_HEADER* obj, NDK_FN_CLOSE_OBJECT closeFn)
{
    KEVENT done;
    KeInitializeEvent(&done, NotificationEvent, FALSE);
    for (;;) {
        NTSTATUS st = closeFn(obj, RdHostClosed, &done);
        if (st == STATUS_PENDING) {
            KeWaitForSingleObject(&done, Executive, KernelMode, FALSE, NULL);
            return;
        }
        if (st == STATUS_SUCCESS) return;
        // Close was refused. The provider still owns references to our buffers.
        RdHostDelay(NULL, 100);
    }
}
#define RDHOST_CLOSE(obj, fn) do { if (obj) { \
    RdHostCloseObject((NDK_OBJECT_HEADER*)(obj), (obj)->Dispatch->fn); (obj) = NULL; \
} } while (0)

static NTSTATUS RdHostFinish(RDHOST_QUEUE* q, NTSTATUS st, PVOID* object, BOOLEAN connecting)
{
    RDHOST_REQUEST* r = &q->request;
    if (st == STATUS_PENDING) {
        LARGE_INTEGER t;
        t.QuadPart = -(LONGLONG)RDHOST_DEADLINE_MS * 10000;
        if (KeWaitForSingleObject(&r->event, Executive, KernelMode, FALSE,
                                  connecting ? &t : NULL) == STATUS_TIMEOUT) {
            // Connector close drains the pending connect/complete-connect callback.
            RDHOST_CLOSE(q->connector, NdkCloseConnector);
            return STATUS_IO_TIMEOUT;
        }
        st = r->status;
        if (object && NT_SUCCESS(st)) *object = r->object;
    }
    KeClearEvent(&r->event);
    if (NT_SUCCESS(st) && object && !*object) return STATUS_INVALID_DEVICE_STATE;
    return st;
}

static VOID RdHostNotify(PVOID ctx, NTSTATUS status)
{
    RDHOST_QUEUE* q = ctx;
    if (!NT_SUCCESS(status)) InterlockedCompareExchange(&q->error, status, 0);
    KeSetEvent(&q->wake, IO_NO_INCREMENT, FALSE);
}

static VOID RdHostDisconnected(PVOID ctx)
{
    RdHostNotify(ctx, STATUS_CONNECTION_DISCONNECTED);
}

static NTSTATUS RdHostWaitCq(RDHOST_QUEUE* q, PVOID request, ULONGLONG deadline, ULONG* bytes)
{
    for (;;) {
        LARGE_INTEGER t;
        NTSTATUS st;
        KeClearEvent(&q->wake);
        st = InterlockedCompareExchange(&q->error, 0, 0);
        if (!NT_SUCCESS(st)) return st;
        st = ProbePollCq(q->cq, &q->completions, request, bytes);
        if (st != STATUS_PENDING) return st;
        q->cq->Dispatch->NdkArmCq(q->cq, NDK_CQ_NOTIFY_ANY);
        st = ProbePollCq(q->cq, &q->completions, request, bytes);
        if (st != STATUS_PENDING) return st;
        t.QuadPart = (LONGLONG)KeQueryInterruptTime() - (LONGLONG)deadline;
        if (t.QuadPart >= 0 ||
            KeWaitForSingleObject(&q->wake, Executive, KernelMode, FALSE, &t) == STATUS_TIMEOUT)
            return STATUS_IO_TIMEOUT;
    }
}

static NTSTATUS RdHostRegion(RDHOST_QUEUE* q, RDHOST_REGION* r, ULONG bytes, ULONG access)
{
    NTSTATUS st;
    r->buffer = ExAllocatePool2(POOL_FLAG_NON_PAGED, bytes, RDHOST_TAG);
    if (!r->buffer) return STATUS_INSUFFICIENT_RESOURCES;
    r->mdl = IoAllocateMdl(r->buffer, bytes, FALSE, FALSE, NULL);
    if (!r->mdl) return STATUS_INSUFFICIENT_RESOURCES;
    MmBuildMdlForNonPagedPool(r->mdl);
    st = q->pd->Dispatch->NdkCreateMr(q->pd, FALSE, RdHostCreated, &q->request, &r->mr);
    st = RdHostFinish(q, st, (PVOID*)&r->mr, FALSE);
    if (!NT_SUCCESS(st)) return st;
    st = r->mr->Dispatch->NdkRegisterMr(r->mr, r->mdl, bytes,
            NDK_MR_FLAG_ALLOW_LOCAL_WRITE | access, RdHostCompleted, &q->request);
    st = RdHostFinish(q, st, NULL, FALSE);
    if (NT_SUCCESS(st)) {
        r->localKey = r->mr->Dispatch->NdkGetLocalTokenFromMr(r->mr);
        if (access) r->remoteKey = r->mr->Dispatch->NdkGetRemoteTokenFromMr(r->mr);
    }
    return st;
}

static VOID RdHostFreeRegion(RDHOST_REGION* r)
{
    RDHOST_CLOSE(r->mr, NdkCloseMr);
    if (r->mdl) IoFreeMdl(r->mdl);
    if (r->buffer) ExFreePoolWithTag(r->buffer, RDHOST_TAG);
}

static NTSTATUS RdHostClose(PVOID connection)
{
    RDHOST_QUEUE* q = connection;
    if (!q) return STATUS_SUCCESS;
    RDHOST_CLOSE(q->connector, NdkCloseConnector);
    if (q->qp) q->qp->Dispatch->NdkFlush(q->qp);
    RDHOST_CLOSE(q->qp, NdkCloseQp);
    RDHOST_CLOSE(q->cq, NdkCloseCq);
    RdHostFreeRegion(&q->fromTarget);
    RdHostFreeRegion(&q->toTarget);
    RdHostFreeRegion(&q->control);
    RDHOST_CLOSE(q->pd, NdkClosePd);
    if (q->adapter) q->dispatch.WskCloseNdkAdapter(q->provider->Client, q->adapter);
    ExFreePoolWithTag(q, RDHOST_TAG);
    return STATUS_SUCCESS;
}

static NTSTATUS RdHostPrepare(RDHOST_QUEUE* q, const NVTCPK_TARGET* target)
{
    NTSTATUS st;
    NDK_VERSION ver = {0};
    ver.Major = 2;
    st = q->provider->Dispatch->WskControlClient(q->provider->Client,
            WSKNDK_GET_WSK_PROVIDER_NDK_DISPATCH, 0, NULL, sizeof(q->dispatch), &q->dispatch, NULL, NULL);
    if (!NT_SUCCESS(st)) return st;
    if (!q->dispatch.WskOpenNdkAdapter || !q->dispatch.WskCloseNdkAdapter) return STATUS_NOT_SUPPORTED;
    st = q->dispatch.WskOpenNdkAdapter(q->provider->Client, ver, target->ifIndex, &q->adapter);
    if (!NT_SUCCESS(st)) return st;
    if (!q->adapter) return STATUS_INVALID_DEVICE_STATE;
    st = q->adapter->Dispatch->NdkCreatePd(q->adapter, RdHostCreated, &q->request, &q->pd);
    st = RdHostFinish(q, st, (PVOID*)&q->pd, FALSE);
    if (!NT_SUCCESS(st)) return st;
    st = q->adapter->Dispatch->NdkCreateCq(q->adapter, RDHOST_DEPTH * 2, RdHostNotify, q, NULL,
            RdHostCreated, &q->request, &q->cq);
    st = RdHostFinish(q, st, (PVOID*)&q->cq, FALSE);
    if (!NT_SUCCESS(st)) return st;
    st = q->pd->Dispatch->NdkCreateQp(q->pd, q->cq, q->cq, NULL, RDHOST_DEPTH, RDHOST_DEPTH,
            1, 1, 0, RdHostCreated, &q->request, &q->qp);
    st = RdHostFinish(q, st, (PVOID*)&q->qp, FALSE);
    if (!NT_SUCCESS(st)) return st;
    st = q->adapter->Dispatch->NdkCreateConnector(q->adapter, RdHostCreated, &q->request, &q->connector);
    st = RdHostFinish(q, st, (PVOID*)&q->connector, FALSE);
    if (!NT_SUCCESS(st)) return st;
    st = RdHostRegion(q, &q->control, PAGE_SIZE, 0);
    if (!NT_SUCCESS(st)) return st;
    st = RdHostRegion(q, &q->toTarget, RDHOST_BYTES, NDK_MR_FLAG_ALLOW_REMOTE_READ);
    if (!NT_SUCCESS(st)) return st;
    return RdHostRegion(q, &q->fromTarget, RDHOST_BYTES, NDK_MR_FLAG_ALLOW_REMOTE_WRITE);
}

static NTSTATUS RdHostCm(RDHOST_QUEUE* q, const NVTCPK_TARGET* target, USHORT cntlid, USHORT* depth)
{
    SOCKADDR_IN local = {0}, remote = {0};
    nvmeof_rdma_request_pd pd;
    NTSTATUS st;
    ULONG inLimit = 0, outLimit = 0, required = 0, size;
    local.sin_family = remote.sin_family = AF_INET;
    local.sin_addr.S_un.S_addr = target->localIPv4;
    remote.sin_addr.S_un.S_addr = target->ipv4NetworkOrder;
    remote.sin_port = RtlUshortByteSwap(target->port);
    nvmeof_rdma_fill_req(&pd, q->qid, *depth, q->qid ? cntlid : 0);
    st = q->connector->Dispatch->NdkConnect(q->connector, q->qp,
            (PSOCKADDR)&local, sizeof(local), (PSOCKADDR)&remote, sizeof(remote),
            1, 1, &pd, sizeof(pd), RdHostCompleted, &q->request);
    st = RdHostFinish(q, st, NULL, TRUE);
    if (!NT_SUCCESS(st)) return st;
    // NDK reports the provider's required capacity, independent of the NVMe
    // private-data format. Query that capacity before retrieving the reply.
    st = q->connector->Dispatch->NdkGetConnectionData(q->connector, NULL, NULL, NULL, &required);
    NvmeofndTrace(L"TraceNdkReplyRequired", required);
    if (!NT_SUCCESS(st)) return st;
    if (required < sizeof(nvmeof_rdma_accept_pd) || required > sizeof(q->peerData))
        return STATUS_INVALID_NETWORK_RESPONSE;
    size = required;
    st = q->connector->Dispatch->NdkGetConnectionData(q->connector, &inLimit, &outLimit,
            q->peerData, &size);
    NvmeofndTrace(L"TraceNdkReplySize", size);
    NvmeofndTrace(L"TraceNdkReplyStatus", (ULONG)st);
    if (!NT_SUCCESS(st)) return st;
    NvmeofndTrace(L"TraceNdkReplyFormat", nvmeof_rd16(q->peerData));
    NvmeofndTrace(L"TraceNdkReplyDepth", nvmeof_rd16(q->peerData + 2));
    NvmeofndTrace(L"TraceNdkInboundReads", inLimit);
    if (size > required) return STATUS_INVALID_NETWORK_RESPONSE;
    *depth = ProbeAdminDepth(q->peerData, size, *depth);
    if (!*depth || !inLimit) return STATUS_INVALID_NETWORK_RESPONSE;
    st = q->connector->Dispatch->NdkCompleteConnect(q->connector, RdHostDisconnected, q,
            RdHostCompleted, &q->request);
    return RdHostFinish(q, st, NULL, TRUE);
}

// The target RDMA-reads writes and RDMA-writes reads. Never publish an SRB,
// capsule or completion buffer under a remotely accessible key.
static int RdHostExchange(void* ctx, uint8_t* sqe, const void* input, uint32_t inBytes,
                          void* output, uint32_t outBytes, uint8_t* cqe)
{
    RDHOST_QUEUE* q = ctx;
    RDHOST_REGION* data = inBytes ? &q->toTarget : &q->fromTarget;
    NDK_SGE recv, send;
    ULONG bytes = 0, length = inBytes + outBytes;
    ULONGLONG deadline = KeQueryInterruptTime() + RDHOST_DEADLINE_MS * 10000ull;
    NTSTATUS st = InterlockedCompareExchange(&q->error, 0, 0);
    if (!NT_SUCCESS(st)) goto fail;
    if (inBytes > RDHOST_BYTES || outBytes > RDHOST_BYTES || (inBytes && outBytes) ||
        (inBytes && !input) || (outBytes && !output)) {
        q->lastStatus = STATUS_INVALID_PARAMETER;
        return 0;
    }
    if (inBytes) RtlCopyMemory(data->buffer, input, inBytes);
    if (outBytes) RtlZeroMemory(data->buffer, outBytes);
    nvmeof_wr16(sqe + 2, ++q->cid);
    nvmeof_sgl_set_keyed((nvmeof_sgl*)(sqe + 24), length ? (ULONG_PTR)data->buffer : 0,
                         length, length ? data->remoteKey : 0);
    send.VirtualAddress = q->control.buffer;
    send.Length = NVMEOF_SQE_SIZE;
    send.MemoryRegionToken = q->control.localKey;
    recv.VirtualAddress = q->control.buffer + NVMEOF_SQE_SIZE;
    recv.Length = NVMEOF_CQE_SIZE;
    recv.MemoryRegionToken = q->control.localKey;
    RtlCopyMemory(send.VirtualAddress, sqe, send.Length);
    st = q->qp->Dispatch->NdkReceive(q->qp, &q->fromTarget, &recv, 1);
    if (!NT_SUCCESS(st)) goto fail;
    st = q->qp->Dispatch->NdkSend(q->qp, &q->toTarget, &send, 1, 0);
    if (!NT_SUCCESS(st)) goto fail;
    st = RdHostWaitCq(q, &q->toTarget, deadline, NULL);
    if (!NT_SUCCESS(st)) goto fail;
    st = RdHostWaitCq(q, &q->fromTarget, deadline, &bytes);
    if (!NT_SUCCESS(st)) goto fail;
    RtlCopyMemory(cqe, recv.VirtualAddress, NVMEOF_CQE_SIZE);
    if (!rdhostResponse(cqe, bytes, q->cid, q->qid)) {
        st = STATUS_INVALID_NETWORK_RESPONSE;
        goto fail;
    }
    q->nvmeStatus = (USHORT)rdhostStatus(cqe);
    if (outBytes && !q->nvmeStatus) RtlCopyMemory(output, data->buffer, outBytes);
    q->lastStatus = STATUS_SUCCESS;
    return 1;

fail:
    InterlockedCompareExchange(&q->error, st, 0);
    q->lastStatus = st;
    return 0;
}

static NTSTATUS RdHostOpen(WSK_PROVIDER_NPI* provider, const NVTCPK_TARGET* target,
                           RDHOST_QUEUE* admin, USHORT* cntlid, PVOID* connection)
{
    RDHOST_QUEUE* q;
    USHORT depth = admin ? admin->ioDepth : RDHOST_DEPTH;
    nvmeof_rdma_host host;
    NTSTATUS st;
    *connection = NULL;
    q = ExAllocatePool2(POOL_FLAG_NON_PAGED, sizeof(*q), RDHOST_TAG);
    if (!q) return STATUS_INSUFFICIENT_RESOURCES;
    q->qid = admin ? 1 : 0;
    q->ioDepth = RDHOST_DEPTH;
    q->provider = provider;
    KeInitializeEvent(&q->request.event, NotificationEvent, FALSE);
    KeInitializeEvent(&q->wake, NotificationEvent, FALSE);
    host.context = q;
    host.exchange = RdHostExchange;
    host.nowMs = RdHostNow;
    host.delayMs = RdHostDelay;
    st = RdHostPrepare(q, target);
    NvmeofndTrace(L"TraceNdkPrepare", (ULONG)st);
    if (NT_SUCCESS(st)) {
        st = RdHostCm(q, target, *cntlid, &depth);
        NvmeofndTrace(L"TraceNdkCm", (ULONG)st);
    }
    if (NT_SUCCESS(st) && (!rdhostConnect(&host, q->qid, depth, cntlid, target->hostId,
            target->subsystemNqn, target->hostNqn) || (!admin && !rdhostEnable(&host, &q->ioDepth)))) {
        st = NT_SUCCESS(q->lastStatus) ? STATUS_IO_DEVICE_ERROR : q->lastStatus;
        NvmeofndTrace(L"TraceNdkNvmeStatus", q->nvmeStatus);
    }
    if (!NT_SUCCESS(st)) {
        RdHostClose(q);
        return st;
    }
    q->lastHeartbeat = RdHostNow(NULL);
    *connection = q;
    return STATUS_SUCCESS;
}

static NTSTATUS RdHostCommand(PVOID conn, UINT8 opcode, UINT32 nsid, UINT64 cdw10_11,
                              UINT32 cdw12, PVOID inData, ULONG inBytes, PVOID outData,
                              ULONG outBytes, UINT8* status)
{
    UCHAR sqe[NVMEOF_SQE_SIZE], cqe[NVMEOF_CQE_SIZE];
    RDHOST_QUEUE* q = conn;
    *status = 0xff;
    if (!q) return NVMEOF_TCPK_CONTROLLER_LOST;
    rdhostCommand(sqe, opcode, nsid, cdw10_11, cdw12);
    if (!RdHostExchange(q, sqe, inData, inBytes, outData, outBytes, cqe))
        return q->error ? NVMEOF_TCPK_CONTROLLER_LOST : q->lastStatus;
    *status = q->nvmeStatus > 255 ? 0xff : (UCHAR)q->nvmeStatus;
    return STATUS_SUCCESS;
}

static NTSTATUS RdHostIdentify(PVOID conn, UINT8 cns, UINT32 nsid, PVOID data)
{
    UINT8 status;
    NTSTATUS st = RdHostCommand(conn, NVMEOF_TCPK_OPC_IDENTIFY, nsid, cns, 0,
            NULL, 0, data, NVMEOF_TCPK_MAX_DATA, &status);
    if (!NT_SUCCESS(st)) return st;
    if (cns == NVMEOF_ID_CNS_NS_DESC_LIST && status == 2) return STATUS_NOT_SUPPORTED;
    return status ? STATUS_IO_DEVICE_ERROR : STATUS_SUCCESS;
}

static NTSTATUS RdHostBatch(PVOID conn, NVTCPK_CMD* cmds, ULONG count)
{
    for (ULONG i = 0; i < count; ++i) {
        NVTCPK_CMD* c = &cmds[i];
        NTSTATUS st = RdHostCommand(conn, c->opcode, c->nsid, c->cdw10_11, c->cdw12,
                c->inData, c->inBytes, c->outData, c->outBytes, &c->status);
        if (!NT_SUCCESS(st)) return st;
        c->done = TRUE;
        c->dataLen = c->status ? 0 : c->outBytes;
    }
    return STATUS_SUCCESS;
}

static BOOLEAN RdHostAlive(RDHOST_QUEUE* q)
{
    UINT8 status;
    if (!q || q->error) return FALSE;
    if (RdHostNow(NULL) - q->lastHeartbeat < NVMEOF_KATO_DEFAULT / 4) return TRUE;
    q->lastHeartbeat = RdHostNow(NULL);
    return NT_SUCCESS(RdHostCommand(q, NVMEOF_OPC_KEEP_ALIVE, 0, 0, 0,
                                    NULL, 0, NULL, 0, &status)) && !status;
}
