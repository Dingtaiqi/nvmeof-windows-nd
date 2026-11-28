// SPDX-License-Identifier: Apache-2.0
// Synchronous NVMe/RDMA host session. The transport owns its registered
// buffers, assigns CIDs and fills in the keyed descriptor immediately before SEND.
#pragma once
#include "nvmeof_wire.h"

typedef struct {
    void* context;
    int (*exchange)(void*, uint8_t*, const void*, uint32_t, void*, uint32_t, uint8_t*);
    uint64_t (*nowMs)(void*);
    void (*delayMs)(void*, unsigned);
} nvmeof_rdma_host;

static inline unsigned rdhostStatus(const uint8_t* cqe)
{
    return (nvmeof_rd16(cqe + 14) >> 1) & 0x7ffu;
}

// Accept both the queue ID and zero (reserved on transports without SQ flow control).
static inline int rdhostResponse(const uint8_t* cqe, unsigned bytes, uint16_t cid, uint16_t qid)
{
    return bytes == NVMEOF_CQE_SIZE && nvmeof_rd16(cqe + 12) == cid &&
           (!nvmeof_rd16(cqe + 10) || nvmeof_rd16(cqe + 10) == qid);
}

static inline void rdhostCommand(uint8_t* sqe, uint8_t opcode, uint32_t nsid,
                                  uint64_t cdw10_11, uint32_t cdw12)
{
    memset(sqe, 0, NVMEOF_SQE_SIZE);
    sqe[0] = opcode;
    sqe[1] = NVMEOF_CMD_FLAGS_METABUF;
    nvmeof_wr32(sqe + 4, nsid);
    nvmeof_wr64(sqe + 40, cdw10_11);
    nvmeof_wr32(sqe + 48, cdw12);
}

static inline int rdhostProperty(nvmeof_rdma_host* host, uint8_t type, uint32_t offset,
                                 int wide, uint64_t* value)
{
    uint8_t sqe[NVMEOF_SQE_SIZE], cqe[NVMEOF_CQE_SIZE];
    rdhostCommand(sqe, NVMEOF_OPC_FABRICS, type, 0, 0);
    sqe[40] = wide ? NVMEOF_PROP_SIZE_8 : NVMEOF_PROP_SIZE_4;
    nvmeof_wr32(sqe + 44, offset);
    if (type == NVMEOF_FCTYPE_PROPERTY_SET) nvmeof_wr64(sqe + 48, *value);
    if (!host->exchange(host->context, sqe, NULL, 0, NULL, 0, cqe) || rdhostStatus(cqe)) return 0;
    if (type == NVMEOF_FCTYPE_PROPERTY_GET) *value = nvmeof_rd64(cqe);
    return 1;
}

static inline int rdhostConnect(nvmeof_rdma_host* host, uint16_t qid, uint16_t depth,
                                 uint16_t* cntlid, const uint8_t* hostId,
                                 const char* subnqn, const char* hostnqn)
{
    nvmeof_connect_data data = {0};
    uint8_t sqe[NVMEOF_SQE_SIZE], cqe[NVMEOF_CQE_SIZE];
    size_t sn = strlen(subnqn), hn = strlen(hostnqn);
    if (!depth || !sn || sn > NVMEOF_NQN_MAX_LEN || !hn || hn > NVMEOF_NQN_MAX_LEN) return 0;
    memcpy(data.host_id, hostId, sizeof(data.host_id));
    memcpy(data.subsysnqn, subnqn, sn);
    memcpy(data.hostnqn, hostnqn, hn);
    data.cntlid = qid ? *cntlid : 0xffffu;
    rdhostCommand(sqe, NVMEOF_OPC_FABRICS, NVMEOF_FCTYPE_CONNECT, 0, 0);
    nvmeof_wr16(sqe + 42, qid);
    nvmeof_wr16(sqe + 44, (uint16_t)(depth - 1));
    nvmeof_wr32(sqe + 48, qid ? 0u : NVMEOF_KATO_DEFAULT);
    if (!host->exchange(host->context, sqe, &data, sizeof(data), NULL, 0, cqe) ||
        rdhostStatus(cqe)) return 0;
    uint32_t result = nvmeof_rd32(cqe);
    if (result >> 16) return 0; // authentication negotiation is unsupported on either queue
    if (!qid) {
        if (result > NVMEOF_CNTLID_MAX) return 0;
        *cntlid = (uint16_t)result;
    }
    return 1;
}

static inline int rdhostEnable(nvmeof_rdma_host* host, uint16_t* ioDepth)
{
    uint64_t cap = 0, cc = 0x00460001u, csts = 0, deadline;
    uint8_t sqe[NVMEOF_SQE_SIZE], cqe[NVMEOF_CQE_SIZE];
    if (!rdhostProperty(host, NVMEOF_FCTYPE_PROPERTY_GET, NVMEOF_PROP_CAP, 1, &cap) ||
        ((cap >> 48) & 15) || !(cap & (1ull << 37))) return 0;
    if (*ioDepth > (uint32_t)(cap & 0xffff) + 1u)
        *ioDepth = (uint16_t)((cap & 0xffff) + 1u);
    if (!rdhostProperty(host, NVMEOF_FCTYPE_PROPERTY_SET, NVMEOF_PROP_CC, 0, &cc)) return 0;
    deadline = host->nowMs(host->context) + (((cap >> 24) & 255u) + 1u) * 500u;
    for (;;) {
        if (!rdhostProperty(host, NVMEOF_FCTYPE_PROPERTY_GET, NVMEOF_PROP_CSTS, 0, &csts) ||
            (csts & NVMEOF_CSTS_CFS)) return 0;
        if (csts & NVMEOF_CSTS_RDY) break;
        if (host->nowMs(host->context) >= deadline) return 0;
        host->delayMs(host->context, 50);
    }
    // Number of Queues is zero based in both halves. Request one pair.
    rdhostCommand(sqe, NVMEOF_OPC_SET_FEATURES, 0, NVMEOF_FID_NUM_QUEUES, 0);
    return host->exchange(host->context, sqe, NULL, 0, NULL, 0, cqe) && !rdhostStatus(cqe);
}
