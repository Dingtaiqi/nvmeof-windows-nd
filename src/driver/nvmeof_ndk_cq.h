// SPDX-License-Identifier: Apache-2.0
// One PASSIVE_LEVEL consumer per CQ. NdkGetCqResults removes the entire
// returned batch, even when the caller currently wants only one request.
#pragma once

#define NVMEOFK_CQ_DEPTH 64u
typedef struct {
    NDK_RESULT Entries[NVMEOFK_CQ_DEPTH];
    ULONG Count;
} NVMEOFK_RESULTS;

static NTSTATUS ProbePollCq(NDK_CQ* cq, NVMEOFK_RESULTS* pending, PVOID request,
                            ULONG* bytes)
{
    ULONG i = 0;
    for (;;) {
        for (; i < pending->Count; ++i) {
            NDK_RESULT* r = &pending->Entries[i];
            if (r->RequestContext == request) {
                NTSTATUS status = r->Status;
                if (bytes) *bytes = r->BytesTransferred;
                --pending->Count;
                if (i < pending->Count)
                    RtlMoveMemory(r, r + 1, (pending->Count - i) * sizeof(*r));
                return status;
            }
        }
        ULONG room = NVMEOFK_CQ_DEPTH - pending->Count;
        if (!room) return STATUS_INVALID_NETWORK_RESPONSE;
        ULONG n = cq->Dispatch->NdkGetCqResults(cq, pending->Entries + i, room);
        if (n > room) return STATUS_INVALID_NETWORK_RESPONSE;
        if (!n) return STATUS_PENDING;
        pending->Count += n;
    }
}

static BOOLEAN ProbeAdminResponseValid(const UCHAR* response, ULONG bytes, USHORT cid)
{
    return bytes == NVMEOF_CQE_SIZE && nvmeof_rd16(response + 12) == cid &&
           nvmeof_rd16(response + 10) == 0;
}

static USHORT ProbeAdminDepth(const UCHAR* reply, ULONG bytes, USHORT localDepth)
{
    if (bytes < sizeof(nvmeof_rdma_accept_pd) || nvmeof_rd16(reply) != 0)
        return 0;
    USHORT peerDepth = nvmeof_rd16(reply + 2);
    return peerDepth < localDepth ? peerDepth : localDepth;
}
