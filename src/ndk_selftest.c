// SPDX-License-Identifier: Apache-2.0
#include <stdio.h>
#include <string.h>
#include "nvmeof_wire.h"

typedef unsigned long ULONG;
typedef unsigned short USHORT;
typedef unsigned char UCHAR, BOOLEAN;
typedef long NTSTATUS;
typedef void *PVOID;
#define STATUS_PENDING 0x103L
#define STATUS_INVALID_NETWORK_RESPONSE (-1L)
#define RtlMoveMemory memmove
typedef struct { PVOID RequestContext; NTSTATUS Status; ULONG BytesTransferred; } NDK_RESULT;
typedef struct NDK_CQ NDK_CQ;
typedef struct { ULONG (*NdkGetCqResults)(NDK_CQ*, NDK_RESULT*, ULONG); } TEST_DISPATCH;
struct NDK_CQ {
    const TEST_DISPATCH *Dispatch;
    NDK_RESULT offered[64];
    ULONG used, next, batch;
};
#include "driver/nvmeof_ndk_cq.h"

static ULONG fetch(NDK_CQ* cq, NDK_RESULT* out, ULONG room)
{
    ULONG n = cq->used - cq->next;
    if (n > room) n = room;
    if (n > cq->batch) n = cq->batch;
    memcpy(out, cq->offered + cq->next, n * sizeof(*out));
    cq->next += n;
    return n;
}

#define CHECK(e) if (!(e)) { fprintf(stderr, "line %d: %s\\n", __LINE__, #e); return 1; }

int main(void)
{
    static const TEST_DISPATCH dispatch = {fetch};
    NDK_CQ cq;
    NVMEOFK_RESULTS saved;
    UCHAR contexts[65], response[16] = {0}, reply[32] = {0};
    ULONG bytes;
    for (ULONG batch = 1; batch <= 64; batch *= 2) {
        memset(&cq, 0, sizeof(cq));
        memset(&saved, 0, sizeof(saved));
        cq.Dispatch = &dispatch;
        cq.batch = batch;
        CHECK(ProbePollCq(&cq, &saved, contexts, NULL) == STATUS_PENDING);
        for (ULONG i = 0; i < 64; ++i) {
            cq.offered[i].RequestContext = contexts + i;
            cq.offered[i].Status = (i == 1 ? -2L : 0);
            cq.offered[i].BytesTransferred = i * 16;
        }
        cq.used = 64;
        CHECK(ProbePollCq(&cq, &saved, contexts + 64, NULL) == STATUS_INVALID_NETWORK_RESPONSE);
        for (ULONG i = 64; i > 0; --i) {
            ULONG k = i - 1;
            CHECK(ProbePollCq(&cq, &saved, contexts + k, &bytes) == (k == 1 ? -2L : 0));
            CHECK(bytes == k * 16);
        }
        CHECK(saved.Count == 0);
        CHECK(ProbePollCq(&cq, &saved, contexts, NULL) == STATUS_PENDING);
    }
    // The provider hands both entries to the send waiter. The early receive
    // must still be available with its original status and length.
    cq.used = 2;
    cq.next = 0;
    CHECK(ProbePollCq(&cq, &saved, contexts + 1, &bytes) == -2L);
    CHECK(bytes == 16 && saved.Count == 1);
    CHECK(ProbePollCq(&cq, &saved, contexts, &bytes) == 0);
    CHECK(bytes == 0 && saved.Count == 0);
    nvmeof_wr16(response + 12, 7);
    CHECK(ProbeAdminResponseValid(response, 16, 7));
    CHECK(!ProbeAdminResponseValid(response, 15, 7));
    CHECK(!ProbeAdminResponseValid(response, 16, 8));
    nvmeof_wr16(response + 10, 1);
    CHECK(!ProbeAdminResponseValid(response, 16, 7));
    CHECK(!ProbeAdminDepth(reply, 32, 16));
    nvmeof_wr16(reply + 2, 8);
    CHECK(ProbeAdminDepth(reply, 32, 16) == 8);
    CHECK(ProbeAdminDepth(reply, 32, 4) == 4);
    CHECK(!ProbeAdminDepth(reply, 3, 16));
    reply[0] = 1;
    CHECK(!ProbeAdminDepth(reply, 32, 16));
    puts("NDK CQ batching, errors, admin completion and connection data: PASS");
    return 0;
}
