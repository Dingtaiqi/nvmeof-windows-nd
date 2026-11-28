// SPDX-License-Identifier: Apache-2.0
#include <stdio.h>
#include <string.h>
#include "nvmeof_rdma_host.h"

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

typedef struct {
    uint64_t cap, now, readyAt;
    unsigned fatal, failSet, calls;
} TEST_CONTROLLER;

static uint64_t clockMs(void* ctx) { return ((TEST_CONTROLLER*)ctx)->now; }
static void delayMs(void* ctx, unsigned ms) { ((TEST_CONTROLLER*)ctx)->now += ms; }

static int adminExchange(void* ctx, uint8_t* sqe, const void* in, uint32_t inLen,
                         void* out, uint32_t outLen, uint8_t* cqe)
{
    TEST_CONTROLLER* ctrl = (TEST_CONTROLLER*)ctx;
    if (in || inLen || out || outLen || sqe[1] != NVMEOF_CMD_FLAGS_METABUF) return 0;
    ++ctrl->calls;
    memset(cqe, 0, NVMEOF_CQE_SIZE);
    if (sqe[0] == NVMEOF_OPC_SET_FEATURES)
        return nvmeof_rd64(sqe + 40) == NVMEOF_FID_NUM_QUEUES;
    if (sqe[0] != NVMEOF_OPC_FABRICS) return 0;
    const unsigned offset = nvmeof_rd32(sqe + 44);
    if (sqe[4] == NVMEOF_FCTYPE_PROPERTY_SET) {
        if (offset != NVMEOF_PROP_CC || nvmeof_rd64(sqe + 48) != 0x460001 || sqe[40]) return 0;
        if (ctrl->failSet) nvmeof_wr16(cqe + 14, 0x200u);
    } else if (sqe[4] != NVMEOF_FCTYPE_PROPERTY_GET) return 0;
    else if (offset == NVMEOF_PROP_CAP && sqe[40] == NVMEOF_PROP_SIZE_8)
        nvmeof_wr64(cqe, ctrl->cap);
    else if (offset == NVMEOF_PROP_CSTS && sqe[40] == 0)
        nvmeof_wr32(cqe, (ctrl->fatal ? NVMEOF_CSTS_CFS : 0u) | (ctrl->now >= ctrl->readyAt ? 1u : 0u));
    else return 0;
    return 1;
}

static int connectReply(void* ctx, uint8_t* sqe, const void* in, uint32_t inLen,
                        void* out, uint32_t outLen, uint8_t* cqe)
{
    if (out || outLen || !in || inLen != NVMEOF_CONNECT_DATA_SIZE ||
        sqe[4] != NVMEOF_FCTYPE_CONNECT) return 0;
    memset(cqe, 0, NVMEOF_CQE_SIZE);
    nvmeof_wr32(cqe, *(const uint32_t*)ctx);
    return 1;
}

static int testHost(void)
{
    TEST_CONTROLLER c = { (1ull << 37) | 3u, 0, 100, 0, 0, 0 };
    nvmeof_rdma_host h = { &c, adminExchange, clockMs, delayMs };
    uint16_t depth = 16;
    uint8_t cqe[16] = {0}, sqe[64];
    CHECK(rdhostEnable(&h, &depth) && depth == 4 && c.now == 100 && c.calls == 6);
    c.now = 0;
    c.readyAt = 2000;
    CHECK(!rdhostEnable(&h, &depth) && c.now == 500);
    c.fatal = 1;
    CHECK(!rdhostEnable(&h, &depth));
    c.fatal = 0;
    c.failSet = 1;
    CHECK(!rdhostEnable(&h, &depth));
    c.failSet = 0;
    c.cap |= 1ull << 48;
    CHECK(!rdhostEnable(&h, &depth));
    rdhostCommand(sqe, NVMEOF_OPC_WRITE, 7, 0x100000002ull, 0x40000007);
    CHECK(sqe[0] == NVMEOF_OPC_WRITE && nvmeof_rd32(sqe + 4) == 7 &&
          nvmeof_rd64(sqe + 40) == 0x100000002ull && nvmeof_rd32(sqe + 48) == 0x40000007);
    nvmeof_wr16(cqe + 12, 91);
    nvmeof_wr16(cqe + 14, 0x201);
    CHECK(rdhostStatus(cqe) == 0x100 && rdhostResponse(cqe, 16, 91, 1));
    nvmeof_wr16(cqe + 10, 1);
    CHECK(rdhostResponse(cqe, 16, 91, 1) && !rdhostResponse(cqe, 16, 91, 2));
    CHECK(!rdhostResponse(cqe, 15, 91, 1) && !rdhostResponse(cqe, 16, 90, 1));
    uint32_t result = 0x10007;
    uint16_t id = 7;
    uint8_t uuid[16] = {1};
    h.context = &result;
    h.exchange = connectReply;
    CHECK(!rdhostConnect(&h, 0, 16, &id, uuid, "subsystem", "host"));
    CHECK(!rdhostConnect(&h, 1, 16, &id, uuid, "subsystem", "host"));
    result = 9;
    CHECK(rdhostConnect(&h, 0, 16, &id, uuid, "subsystem", "host") && id == 9);
    result = 0;
    CHECK(rdhostConnect(&h, 1, 16, &id, uuid, "subsystem", "host") && id == 9);
    return 0;
}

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
    CHECK(testHost() == 0);
    puts("RDMA host readiness, queue limits, controller errors and 64-bit LBA: PASS");
    puts("NDK CQ batching, errors, admin completion and connection data: PASS");
    return 0;
}
