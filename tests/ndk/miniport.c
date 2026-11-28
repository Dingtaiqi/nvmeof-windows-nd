// SPDX-License-Identifier: Apache-2.0
// Test-only NDKPI provider. The production miniport and NDK client run unchanged
// above the WSK capture boundary. Each PD has its own keys and registrations.
#include <ntifs.h>
#include "../../src/driver/nvmeof_tcpk.h"
#include <ndkpi.h>
#include <wskndk.h>
#include "../../src/nvmeof_wire.h"

#define QA_TAG 'tqdN'
#define QA_KEY L"\\Registry\\Machine\\System\\CurrentControlSet\\Services\\nvmeofndkqa\\Parameters"
#define QA_NSID 7u
#define QA_BLOCKS 98304u
static UCHAR media[QA_BLOCKS * 512u];
static volatile LONG nextKey, lastFault;
typedef struct {
    NDK_MR mr;
    PUCHAR base;
    SIZE_T size;
    ULONG flags, key;
} QA_MR;
typedef struct {
    NDK_PD pd;
    QA_MR* regions[3];
    ULONG count;
} QA_PD;
typedef struct {
    NDK_CQ cq;
    NDK_RESULT wc[2];
    ULONG count;
} QA_CQ;
typedef struct {
    NDK_QP qp;
    QA_PD* pd;
    QA_CQ* cq;
    NDK_SGE receive;
    PVOID recvContext;
    USHORT qid;
    struct _QA_STREAM* stream;
} QA_QP;
typedef struct {
    NDK_CONNECTOR connector;
    nvmeof_rdma_accept_pd reply;
} QA_CONNECTOR;

static NTSTATUS QaClose(NDK_OBJECT_HEADER* obj, NDK_FN_CLOSE_COMPLETION cb, PVOID context)
{
    ExFreePoolWithTag(obj, QA_TAG);
    cb(context);
    return STATUS_PENDING;
}

static NTSTATUS QaRegister(NDK_MR* mr, PMDL mdl, SIZE_T len, ULONG flags,
                           NDK_FN_REQUEST_COMPLETION cb, PVOID context)
{
    QA_MR* r = (QA_MR*)mr;
    if (!len || len > MmGetMdlByteCount(mdl)) return STATUS_INVALID_PARAMETER;
    r->base = MmGetMdlVirtualAddress(mdl);
    r->size = len;
    r->flags = flags;
    cb(context, STATUS_SUCCESS);
    return STATUS_PENDING;
}

static UINT32 QaLocalKey(NDK_MR* mr) { return ((QA_MR*)mr)->key; }
static UINT32 QaRemoteKey(NDK_MR* mr) { return ((QA_MR*)mr)->key | 0x80000000u; }
static const NDK_MR_DISPATCH mrTable = {
    .NdkCloseMr = QaClose, .NdkRegisterMr = QaRegister,
    .NdkGetLocalTokenFromMr = QaLocalKey, .NdkGetRemoteTokenFromMr = QaRemoteKey
};
static NTSTATUS QaCreateMr(NDK_PD* pd, BOOLEAN fast, NDK_FN_CREATE_COMPLETION cb,
                           PVOID ctx, NDK_MR** out)
{
    QA_PD* p = (QA_PD*)pd;
    QA_MR* r;
    if (p->count >= RTL_NUMBER_OF(p->regions) || fast) return STATUS_INVALID_PARAMETER;
    r = ExAllocatePool2(POOL_FLAG_NON_PAGED, sizeof(*r), QA_TAG);
    if (!r) return STATUS_INSUFFICIENT_RESOURCES;
    p->regions[p->count++] = r;
    r->mr.Dispatch = &mrTable;
    r->key = (ULONG)InterlockedIncrement(&nextKey);
    *out = NULL;
    cb(ctx, STATUS_SUCCESS, &r->mr.Header);
    return STATUS_PENDING;
}

static PUCHAR QaResolve(QA_PD* pd, ULONG key, ULONGLONG addr, ULONG len, ULONG access)
{
    for (ULONG n = 0; n < pd->count; ++n) {
        QA_MR* r = pd->regions[n];
        ULONGLONG base = (ULONG_PTR)r->base;
        ULONG token = access ? QaRemoteKey(&r->mr) : QaLocalKey(&r->mr);
        if (token == key && (r->flags & access) == access && addr >= base &&
            len <= r->size && addr - base <= r->size - len) return r->base + (SIZE_T)(addr - base);
    }
    return NULL;
}

#include "peer.h"

static ULONG QaSetting(PWSTR name)
{
    ULONG value = 0, fallback = 0;
    RTL_QUERY_REGISTRY_TABLE query[2] = {0};
    query[0].Flags = RTL_QUERY_REGISTRY_DIRECT | RTL_QUERY_REGISTRY_TYPECHECK;
    query[0].Name = name;
    query[0].EntryContext = &value;
    query[0].DefaultType = REG_DWORD | (REG_DWORD << RTL_QUERY_REGISTRY_TYPECHECK_SHIFT);
    query[0].DefaultData = &fallback;
    query[0].DefaultLength = sizeof(fallback);
    (void)RtlQueryRegistryValues(RTL_REGISTRY_ABSOLUTE, QA_KEY, query, NULL, NULL);
    return value;
}

static USHORT QaExecute(QA_QP* q, PUCHAR s, PUCHAR c)
{
    ULONG len = nvmeof_rd32(s + 32) & 0xffffff, key = nvmeof_rd32(s + 35);
    ULONGLONG va = nvmeof_rd64(s + 24);
    PUCHAR data = NULL;
    if (s[1] != NVMEOF_CMD_FLAGS_METABUF || s[39] != 0x40) return 2;
    if (len) {
        BOOLEAN tx = s[0] == NVMEOF_OPC_WRITE || s[0] == NVMEOF_OPC_FABRICS;
        data = QaResolve(q->pd, key, va, len, tx ? NDK_MR_FLAG_ALLOW_REMOTE_READ : NDK_MR_FLAG_ALLOW_REMOTE_WRITE);
        if (!data) return 2;
    } else if (key || va) return 2;
    if (s[0] == NVMEOF_OPC_FABRICS) {
        if (s[4] == NVMEOF_FCTYPE_CONNECT) {
            if (len != 1024 || nvmeof_rd16(s + 42) != q->qid ||
                nvmeof_rd16(data + 16) != (q->qid ? 7 : 0xffff) ||
                strcmp((const char*)data + 256, "nqn.2026-11.test:ndk-fixture")) return 2;
            nvmeof_wr32(c, 7);
            return 0;
        }
        if (q->qid || len) return 2;
        if (s[4] == NVMEOF_FCTYPE_PROPERTY_GET) {
            if (nvmeof_rd32(s + 44) == NVMEOF_PROP_CAP) nvmeof_wr64(c, NVMEOF_CAP_VALUE);
            else if (nvmeof_rd32(s + 44) == NVMEOF_PROP_CSTS) nvmeof_wr32(c, 1);
            else return 2;
            return 0;
        }
        return s[4] == NVMEOF_FCTYPE_PROPERTY_SET && nvmeof_rd32(s + 44) == NVMEOF_PROP_CC &&
               nvmeof_rd32(s + 48) == 0x460001 ? 0 : 2;
    }
    if (!q->qid) {
        if (s[0] == NVMEOF_OPC_SET_FEATURES) return nvmeof_rd32(s + 40) == 7 && !len ? 0 : 2;
        if (s[0] == NVMEOF_OPC_KEEP_ALIVE) return len ? 2 : 0;
        if (s[0] != NVMEOF_OPC_IDENTIFY || len != 4096) return 2;
        RtlZeroMemory(data, len);
        if (s[40] == 1) {
            RtlCopyMemory(data + 4, "NDK-REGRESSION-00001", 20);
            data[NVMEOF_ID_CTRL_OFF_VWC] = NVMEOF_CTRL_VWC_PRESENT;
            nvmeof_wr16(data + 78, 7);
            nvmeof_wr32(data + NVMEOF_ID_CTRL_OFF_SGLS, NVMEOF_CTRL_SGLS_KEYED);
        } else if (s[40] == 0 && nvmeof_rd32(s + 4) == QA_NSID) {
            nvmeof_wr64(data, QA_BLOCKS);
            data[130] = 9;
        } else if (s[40] == 3 && nvmeof_rd32(s + 4) == QA_NSID) {
            data[0] = NVMEOF_NIDT_UUID;
            data[1] = 16;
            memcpy(data + 4, "NDK-fixture-UUID", 16);
        } else return 2;
        return 0;
    }
    if (nvmeof_rd32(s + 4) != QA_NSID) return 0xb;
    if (s[0] == NVMEOF_OPC_FLUSH) return len ? 2 : 0;
    ULONGLONG lba = nvmeof_rd64(s + 40);
    ULONG blocks = nvmeof_rd16(s + 48) + 1u;
    if (lba >= QA_BLOCKS || blocks > QA_BLOCKS - lba || len != blocks * 512u) return 0x80;
    if (s[0] == NVMEOF_OPC_READ) {
        ULONG fault = QaSetting(L"CorruptNextRead");
        if (fault && (ULONG)InterlockedExchange(&lastFault, (LONG)fault) != fault)
            nvmeof_wr16(c + 12, (USHORT)(1 + nvmeof_rd16(s + 2)));
        RtlCopyMemory(data, media + (SIZE_T)lba * 512, len);
    } else if (s[0] == NVMEOF_OPC_WRITE) {
        RtlCopyMemory(media + (SIZE_T)lba * 512, data, len);
    } else return 1;
    return 0;
}

static NTSTATUS QaReceive(NDK_QP* qp, PVOID ctx, const NDK_SGE* sge, ULONG n)
{
    QA_QP* q = (QA_QP*)qp;
    if (q->recvContext || n != 1 || sge->Length != 16 || !ctx) return STATUS_INVALID_PARAMETER;
    q->receive = *sge;
    q->recvContext = ctx;
    return STATUS_SUCCESS;
}
static NTSTATUS QaSend(NDK_QP* qp, PVOID ctx, const NDK_SGE* sge, ULONG n, ULONG flags)
{
    QA_QP* q = (QA_QP*)qp;
    QA_CQ* cq = q->cq;
    if (!q->recvContext || cq->count || n != 1 || sge->Length != 64 || flags) return STATUS_INVALID_PARAMETER;
    PUCHAR s = QaResolve(q->pd, sge->MemoryRegionToken, (ULONG_PTR)sge->VirtualAddress, 64, 0);
    PUCHAR c = QaResolve(q->pd, q->receive.MemoryRegionToken, (ULONG_PTR)q->receive.VirtualAddress, 16, 0);
    if (!s || !c) return STATUS_INVALID_PARAMETER;
    RtlZeroMemory(c, 16);
    nvmeof_wr16(c + 12, nvmeof_rd16(s + 2));
    nvmeof_wr16(c + 10, q->qid);
    if (q->stream) {
        NTSTATUS st = QaPeerSend(q, s, c);
        if (!NT_SUCCESS(st)) return st;
    } else {
        nvmeof_wr16(c + 14, (USHORT)(QaExecute(q, s, c) << 1));
    }
    cq->wc[0].RequestContext = q->recvContext; // receive first, both in one poll
    cq->wc[0].BytesTransferred = 16;
    cq->wc[1].RequestContext = ctx;
    cq->count = 2;
    q->recvContext = NULL;
    return STATUS_SUCCESS;
}
static VOID QaFlush(NDK_QP* qp) { ((QA_QP*)qp)->recvContext = NULL; }
static NTSTATUS QaCloseQp(NDK_OBJECT_HEADER* obj, NDK_FN_CLOSE_COMPLETION cb, PVOID ctx)
{
    QaStreamClose(((QA_QP*)obj)->stream);
    return QaClose(obj, cb, ctx);
}
static const NDK_QP_DISPATCH qpTable = {
    .NdkCloseQp = QaCloseQp, .NdkFlush = QaFlush, .NdkReceive = QaReceive, .NdkSend = QaSend
};
static ULONG QaPoll(NDK_CQ* cq, NDK_RESULT* results, ULONG size)
{
    QA_CQ* c = (QA_CQ*)cq;
    ULONG n = min(c->count, size);
    RtlCopyMemory(results, c->wc, n * sizeof(*results));
    c->count -= n;
    RtlMoveMemory(c->wc, c->wc + n, c->count * sizeof(*results));
    return n;
}
static VOID QaArm(NDK_CQ* cq, ULONG type) { UNREFERENCED_PARAMETER(cq); UNREFERENCED_PARAMETER(type); }
static const NDK_CQ_DISPATCH cqTable = {.NdkCloseCq = QaClose, .NdkGetCqResults = QaPoll, .NdkArmCq = QaArm};

static NTSTATUS QaCreateQp(NDK_PD* pd, NDK_CQ* rcq, NDK_CQ* scq, PVOID qpCtx,
                           ULONG rd, ULONG sd, ULONG rs, ULONG ss, ULONG inl,
                           NDK_FN_CREATE_COMPLETION cb, PVOID ctx, NDK_QP** out)
{
    UNREFERENCED_PARAMETER(qpCtx); UNREFERENCED_PARAMETER(ctx); UNREFERENCED_PARAMETER(cb);
    if (rcq != scq || !rd || !sd || rs != 1 || ss != 1 || inl) return STATUS_INVALID_PARAMETER;
    QA_QP* q = ExAllocatePool2(POOL_FLAG_NON_PAGED, sizeof(*q), QA_TAG);
    if (!q) return STATUS_INSUFFICIENT_RESOURCES;
    q->pd = (QA_PD*)pd;
    q->cq = (QA_CQ*)rcq;
    q->qp.Dispatch = &qpTable;
    *out = &q->qp;
    return STATUS_SUCCESS;
}
static const NDK_PD_DISPATCH pdTable = {.NdkClosePd = QaClose, .NdkCreateQp = QaCreateQp, .NdkCreateMr = QaCreateMr};

static NTSTATUS QaConnect(NDK_CONNECTOR* con, NDK_QP* qp, const PSOCKADDR src, ULONG sl,
                          const PSOCKADDR dest, ULONG dl, ULONG ir, ULONG orl, const PVOID pd, ULONG len,
                          NDK_FN_REQUEST_COMPLETION cb, PVOID ctx)
{
    UNREFERENCED_PARAMETER(con); UNREFERENCED_PARAMETER(cb); UNREFERENCED_PARAMETER(ctx);
    if (!ir || !orl || sl != sizeof(SOCKADDR_IN) || dl != sl || src->sa_family != AF_INET ||
        dest->sa_family != AF_INET || len != 32 || nvmeof_rd16(pd) != 0) return STATUS_INVALID_PARAMETER;
    QA_QP* q = (QA_QP*)qp;
    QA_CONNECTOR* c = (QA_CONNECTOR*)con;
    q->qid = nvmeof_rd16((PUCHAR)pd + 2);
    c->reply.crqsize = 8;
    ULONG port = QaSetting(L"TestPeerLoopbackPort");
    if (port) {
        if (port > 65535) return STATUS_INVALID_PARAMETER;
        q->stream = ExAllocatePool2(POOL_FLAG_NON_PAGED, sizeof(QA_STREAM), QA_TAG);
        if (!q->stream) return STATUS_INSUFFICIENT_RESOURCES;
        NTSTATUS st = QaStreamOpen(q->stream, (USHORT)port);
        if (!NT_SUCCESS(st)) return st;
        RtlCopyMemory(q->stream->frame, pd, len);
        st = QaTransfer(q->stream, len, TRUE);
        if (!NT_SUCCESS(st)) return st;
        st = QaTransfer(q->stream, sizeof(c->reply), FALSE);
        if (!NT_SUCCESS(st)) return st;
        RtlCopyMemory(&c->reply, q->stream->frame, sizeof(c->reply));
    }
    return STATUS_SUCCESS;
}
static NTSTATUS QaConnData(NDK_CONNECTOR* con, ULONG* ir, ULONG* ord, PVOID pd, ULONG* size)
{
    ULONG capacity = *size;
    *size = sizeof(nvmeof_rdma_accept_pd);
    if (ir) *ir = 1;
    if (ord) *ord = 1;
    if (!pd) return capacity ? STATUS_INVALID_PARAMETER : STATUS_SUCCESS;
    RtlCopyMemory(pd, &((QA_CONNECTOR*)con)->reply, min(capacity, *size));
    return capacity < *size ? STATUS_BUFFER_TOO_SMALL : STATUS_SUCCESS;
}
static NTSTATUS QaConnected(NDK_CONNECTOR* c, NDK_FN_DISCONNECT_EVENT_CALLBACK dc, PVOID dctx,
                            NDK_FN_REQUEST_COMPLETION cb, PVOID ctx)
{
    UNREFERENCED_PARAMETER(c); UNREFERENCED_PARAMETER(dc); UNREFERENCED_PARAMETER(dctx);
    cb(ctx, STATUS_SUCCESS);
    return STATUS_PENDING;
}
static const NDK_CONNECTOR_DISPATCH conTable = {
    .NdkCloseConnector = QaClose, .NdkConnect = QaConnect,
    .NdkGetConnectionData = QaConnData, .NdkCompleteConnect = QaConnected
};
static NTSTATUS QaCreatePd(NDK_ADAPTER* a, NDK_FN_CREATE_COMPLETION cb, PVOID ctx, NDK_PD** out)
{
    UNREFERENCED_PARAMETER(a); UNREFERENCED_PARAMETER(cb); UNREFERENCED_PARAMETER(ctx);
    QA_PD* p = ExAllocatePool2(POOL_FLAG_NON_PAGED, sizeof(*p), QA_TAG);
    if (!p) return STATUS_INSUFFICIENT_RESOURCES;
    p->pd.Dispatch = &pdTable;
    *out = &p->pd;
    return STATUS_SUCCESS;
}
static NTSTATUS QaCreateCq(NDK_ADAPTER* a, ULONG depth, NDK_FN_CQ_NOTIFICATION_CALLBACK notify,
                           PVOID nctx, GROUP_AFFINITY* aff, NDK_FN_CREATE_COMPLETION cb,
                           PVOID ctx, NDK_CQ** out)
{
    UNREFERENCED_PARAMETER(a); UNREFERENCED_PARAMETER(notify); UNREFERENCED_PARAMETER(nctx);
    UNREFERENCED_PARAMETER(aff); UNREFERENCED_PARAMETER(cb); UNREFERENCED_PARAMETER(ctx);
    if (depth < 2) return STATUS_INVALID_PARAMETER;
    QA_CQ* q = ExAllocatePool2(POOL_FLAG_NON_PAGED, sizeof(*q), QA_TAG);
    if (!q) return STATUS_INSUFFICIENT_RESOURCES;
    q->cq.Dispatch = &cqTable;
    *out = &q->cq;
    return STATUS_SUCCESS;
}
static NTSTATUS QaCreateConnector(NDK_ADAPTER* a, NDK_FN_CREATE_COMPLETION cb, PVOID ctx, NDK_CONNECTOR** out)
{
    UNREFERENCED_PARAMETER(a); UNREFERENCED_PARAMETER(cb); UNREFERENCED_PARAMETER(ctx);
    *out = ExAllocatePool2(POOL_FLAG_NON_PAGED, sizeof(QA_CONNECTOR), QA_TAG);
    if (!*out) return STATUS_INSUFFICIENT_RESOURCES;
    (*out)->Dispatch = &conTable;
    return STATUS_SUCCESS;
}
static const NDK_ADAPTER_DISPATCH adapterTable = {
    .NdkCreatePd = QaCreatePd, .NdkCreateCq = QaCreateCq, .NdkCreateConnector = QaCreateConnector
};
static NTSTATUS WSKAPI QaOpen(PWSK_CLIENT c, NDK_VERSION v, NET_IFINDEX index, NDK_ADAPTER** out)
{
    UNREFERENCED_PARAMETER(c);
    if (v.Major != 2 || !index) return STATUS_INVALID_PARAMETER;
    *out = ExAllocatePool2(POOL_FLAG_NON_PAGED, sizeof(**out), QA_TAG);
    if (!*out) return STATUS_INSUFFICIENT_RESOURCES;
    (*out)->Dispatch = &adapterTable;
    return STATUS_SUCCESS;
}
static VOID WSKAPI QaCloseAdapter(PWSK_CLIENT c, NDK_ADAPTER* a)
{
    UNREFERENCED_PARAMETER(c);
    ExFreePoolWithTag(a, QA_TAG);
}
static NTSTATUS WSKAPI QaControl(PWSK_CLIENT c, ULONG code, SIZE_T input, PVOID in, SIZE_T output,
                                 PVOID out, SIZE_T* returned, PIRP irp)
{
    UNREFERENCED_PARAMETER(c); UNREFERENCED_PARAMETER(in); UNREFERENCED_PARAMETER(returned); UNREFERENCED_PARAMETER(irp);
    if (code != WSKNDK_GET_WSK_PROVIDER_NDK_DISPATCH || input || output != sizeof(WSK_PROVIDER_NDK_DISPATCH))
        return STATUS_NOT_SUPPORTED;
    WSK_PROVIDER_NDK_DISPATCH d = {QaOpen, QaCloseAdapter};
    RtlCopyMemory(out, &d, sizeof(d));
    return STATUS_SUCCESS;
}
static const WSK_PROVIDER_DISPATCH wskTable = {.WskControlClient = QaControl};
static NTSTATUS QaCapture(PWSK_REGISTRATION r, ULONG wait, WSK_PROVIDER_NPI* out)
{
    UNREFERENCED_PARAMETER(r); UNREFERENCED_PARAMETER(wait);
    out->Client = NULL;
    out->Dispatch = &wskTable;
    return STATUS_SUCCESS;
}
#define WskCaptureProviderNPI QaCapture
#define WskReleaseProviderNPI(r) ((void)(r))
#define NVMEOFND_REG_KEY QA_KEY
#include "../../src/driver/nvmeofnd.c"
