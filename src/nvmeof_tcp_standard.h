/* SPDX-FileCopyrightText: 2026 Dingtaiqi
 * SPDX-License-Identifier: Apache-2.0
 *
 * NVMe/TCP transport with no negotiated digests. The original local target
 * uses the encodings in nvmeof_tcp.h. Share its byte accessors and PDU types.
 */
#ifndef NVMEOF_TCP_STANDARD_H
#define NVMEOF_TCP_STANDARD_H

#include "nvmeof_tcp.h"
#include "nvmeof_wire.h"

#define NVMEOF_TCP_DATA_LAST    0x04u
#define NVMEOF_TCP_DATA_SUCCESS 0x08u
#define NVMEOF_TCP_SGL_METABUF  0x40u
#define NVMEOF_TCP_MAX_CPDA     31u
#define NVMEOF_TCP_CC_ENABLE    0x00460001u /* IOSQES=6, IOCQES=4, MPS=0, EN=1 */
#define NVMEOF_TCP_CSTS_RDY     0x01u
#define NVMEOF_TCP_CSTS_CFS     0x02u
#define NVMEOF_TCP_FEAT_QUEUES  7u

static inline void nvmeofTcpStdIcReq(uint8_t* p)
{
    NVMEOF_TCP_HDR h = {NVMEOF_TCP_ICREQ, 0, NVMEOF_TCP_ICREQ_LEN, 0, NVMEOF_TCP_ICREQ_LEN};
    /* PFV 0, four-byte HPDA, one outstanding R2T per command, no digests. */
    memset(p, 0, NVMEOF_TCP_ICREQ_LEN);
    nvmeofTcpWriteHdr(p, &h);
}

static inline int nvmeofTcpStdIcResp(const uint8_t* p, unsigned len,
                                     unsigned* align, uint32_t* maxH2c)
{
    NVMEOF_TCP_HDR h;
    uint32_t maxData;
    if (len != NVMEOF_TCP_ICREQ_LEN) return -1;
    nvmeofTcpReadHdr(p, &h);
    maxData = nvmeofTcpGet32(p, 12);
    if (h.type != NVMEOF_TCP_ICRESP || h.flags != 0 || h.hlen != len ||
        h.pdo != 0 || h.plen != len || p[8] != 0 || p[9] != 0 ||
        p[10] > NVMEOF_TCP_MAX_CPDA || p[11] != 0 ||
        maxData == 0 || (maxData & 3u) != 0) {
        return -1;
    }
    *align = 4u * (p[10] + 1u);
    *maxH2c = maxData;
    return 0;
}

/* PDU offset is rounded even for CPDA alignments like twelve bytes. */
static inline unsigned nvmeofTcpStdHeader(uint8_t* p, uint8_t type, uint8_t flags,
                                          uint8_t hlen, unsigned align, uint32_t dataLen)
{
    NVMEOF_TCP_HDR h = {type, flags, hlen, 0, hlen};
    if (dataLen != 0) {
        h.pdo = (uint8_t)(((hlen + align - 1u) / align) * align);
        h.plen = h.pdo + dataLen;
        memset(p + hlen, 0, h.pdo - hlen);
    }
    nvmeofTcpWriteHdr(p, &h);
    return dataLen != 0 ? h.pdo : hlen;
}

static inline void nvmeofTcpStdSgl(uint8_t* sqe, uint32_t dataLen, int inCapsule)
{
    nvmeof_sgl descriptor;
    sqe[1] |= NVMEOF_TCP_SGL_METABUF;
    nvmeof_sgl_set_unkeyed(&descriptor, 0, dataLen,
        (uint8_t)(inCapsule ? NVMEOF_SGL_TYPE_DATA_BLOCK : NVMEOF_SGL_TYPE_TRANSPORT_DATA),
        (uint8_t)(inCapsule ? NVMEOF_SGL_SUBTYPE_OFFSET : NVMEOF_SGL_SUBTYPE_TRANSPORT_A));
    memcpy(sqe + 24, descriptor.raw, sizeof(descriptor.raw));
}

static inline void nvmeofTcpStdConnectSqe(uint8_t* sqe, uint16_t cid, uint16_t qid,
                                          uint16_t sqsize)
{
    memset(sqe, 0, NVMEOF_TCP_SQE_LEN);
    sqe[0] = NVMEOF_OPC_FABRICS;
    nvmeof_wr16(sqe + 2, cid);
    sqe[4] = NVMEOF_FCTYPE_CONNECT;
    nvmeof_wr16(sqe + 42, qid);
    nvmeof_wr16(sqe + 44, sqsize);
    sqe[46] = NVMEOF_CONNECT_CATTR_SQDISABLE;
    nvmeofTcpStdSgl(sqe, NVMEOF_CONNECT_DATA_SIZE, 1);
}

static inline void nvmeofTcpStdPropertySqe(uint8_t* sqe, uint16_t cid, uint8_t fctype,
                                           uint32_t offset, int wide, uint64_t value)
{
    memset(sqe, 0, NVMEOF_TCP_SQE_LEN);
    sqe[0] = NVMEOF_OPC_FABRICS;
    nvmeof_wr16(sqe + 2, cid);
    sqe[4] = fctype;
    sqe[40] = wide ? NVMEOF_PROP_SIZE_8 : NVMEOF_PROP_SIZE_4;
    nvmeofTcpPut32(sqe, 44, offset);
    nvmeof_wr64(sqe + 48, value);
    nvmeofTcpStdSgl(sqe, 0, 0);
}

static inline int nvmeofTcpStdRange(uint32_t offset, uint32_t len,
                                    uint32_t next, uint32_t limit)
{
    return offset == next && offset <= limit && len != 0 &&
           len <= limit - offset && ((offset | len) & 3u) == 0;
}

/* Identify Namespace Descriptor List uses a four-byte header per identifier.
 * Return 1 for a UUID, 0 if absent, and -1 for an invalid descriptor list. */
static inline int nvmeofTcpStdNamespaceUuid(const uint8_t* list, unsigned bytes,
                                            uint8_t* uuid)
{
    int found = 0;
    memset(uuid, 0, NVMEOF_NIDT_UUID_LEN);
    while (bytes >= 4) {
        unsigned len = list[1];
        if (len == 0) return found;
        if (len > bytes - 4) return -1;
        if (list[0] == NVMEOF_NIDT_UUID) {
            if (len != NVMEOF_NIDT_UUID_LEN || found) return -1;
            memcpy(uuid, list + 4, NVMEOF_NIDT_UUID_LEN);
            found = 1;
        }
        list += 4 + len;
        bytes -= 4 + len;
    }
    return bytes == 0 ? found : -1;
}

#endif /* NVMEOF_TCP_STANDARD_H */
