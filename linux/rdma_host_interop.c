// SPDX-License-Identifier: Apache-2.0
// Exercise the Windows miniport's capsule builders and bring-up against stock
// nvmet-rdma. Linux verbs replaces Windows NDKPI for this integration test.
// Uses only a newly prepared scratch export with the exact test NQN/geometry.
#include <arpa/inet.h>
#include <errno.h>
#include <inttypes.h>
#include <poll.h>
#include <stdio.h>
#include <stdlib.h>
#include <time.h>
#include <unistd.h>
#include <rdma/rdma_cma.h>
#include "../src/nvmeof_rdma_host.h"

#define TEST_NQN "nqn.2026-11.test:native-ndk-9197"
#define HOST_NQN "nqn.2026-11.test:ndk-host-9197"
#define MAX_BYTES 65536u
struct queue {
    struct rdma_event_channel *ec;
    struct rdma_cm_id *id;
    struct ibv_pd *pd;
    struct ibv_cq *cq;
    struct ibv_mr *cmr, *txmr, *rxmr;
    uint8_t control[80], tx[MAX_BYTES], rx[MAX_BYTES];
    uint16_t qid, cid, depth;
};
static uint64_t now_ms(void* ctx)
{
    struct timespec t;
    (void)ctx;
    clock_gettime(CLOCK_MONOTONIC, &t);
    return (uint64_t)t.tv_sec * 1000 + (uint64_t)t.tv_nsec / 1000000;
}
static void pause_ms(void* ctx, unsigned ms) { (void)ctx; usleep(ms * 1000u); }

static int event(struct queue* q, enum rdma_cm_event_type expected)
{
    struct rdma_cm_event* e;
    struct pollfd p = { .fd = q->ec->fd, .events = POLLIN };
    if (poll(&p, 1, 8000) <= 0 || rdma_get_cm_event(q->ec, &e)) return 0;
    int ok = !e->status && e->event == expected;
    if (!ok) fprintf(stderr, "CM %s status %d\n", rdma_event_str(e->event), e->status);
    if (ok && expected == RDMA_CM_EVENT_ESTABLISHED) {
        const uint8_t* bytes = e->param.conn.private_data;
        ok = bytes && e->param.conn.private_data_len >= sizeof(nvmeof_rdma_accept_pd) &&
             nvmeof_rd16(bytes) == 0 && nvmeof_rd16(bytes + 2) != 0;
        if (ok && nvmeof_rd16(bytes + 2) < q->depth) q->depth = nvmeof_rd16(bytes + 2);
    }
    rdma_ack_cm_event(e);
    return ok;
}

static int open_queue(struct queue* q, const struct sockaddr_in* peer, uint16_t cntlid)
{
    nvmeof_rdma_request_pd data;
    struct rdma_conn_param param = {0};
    struct ibv_qp_init_attr attr = {0};
    q->ec = rdma_create_event_channel();
    if (!q->ec || rdma_create_id(q->ec, &q->id, NULL, RDMA_PS_TCP) ||
        rdma_resolve_addr(q->id, NULL, (struct sockaddr*)peer, 5000) ||
        !event(q, RDMA_CM_EVENT_ADDR_RESOLVED) || rdma_resolve_route(q->id, 5000) ||
        !event(q, RDMA_CM_EVENT_ROUTE_RESOLVED)) return 0;
    q->pd = ibv_alloc_pd(q->id->verbs);
    q->cq = ibv_create_cq(q->id->verbs, 32, NULL, NULL, 0);
    if (!q->pd || !q->cq) return 0;
    attr.send_cq = attr.recv_cq = q->cq;
    attr.cap.max_send_wr = attr.cap.max_recv_wr = 16;
    attr.cap.max_send_sge = attr.cap.max_recv_sge = 1;
    attr.qp_type = IBV_QPT_RC;
    if (rdma_create_qp(q->id, q->pd, &attr)) return 0;
    q->cmr = ibv_reg_mr(q->pd, q->control, sizeof(q->control), IBV_ACCESS_LOCAL_WRITE);
    q->txmr = ibv_reg_mr(q->pd, q->tx, sizeof(q->tx), IBV_ACCESS_REMOTE_READ);
    q->rxmr = ibv_reg_mr(q->pd, q->rx, sizeof(q->rx), IBV_ACCESS_LOCAL_WRITE | IBV_ACCESS_REMOTE_WRITE);
    if (!q->cmr || !q->txmr || !q->rxmr) return 0;
    nvmeof_rdma_fill_req(&data, q->qid, q->depth, q->qid ? cntlid : 0);
    param.private_data = &data;
    param.private_data_len = sizeof(data);
    param.initiator_depth = param.responder_resources = 1;
    param.retry_count = 7;
    param.rnr_retry_count = 7;
    return !rdma_connect(q->id, &param) && event(q, RDMA_CM_EVENT_ESTABLISHED);
}

static int exchange(void* ctx, uint8_t* sqe, const void* in, uint32_t in_len,
                    void* out, uint32_t out_len, uint8_t* cqe)
{
    struct queue* q = ctx;
    struct ibv_sge recv = {(uintptr_t)(q->control + 64), 16, q->cmr->lkey};
    struct ibv_sge send = {(uintptr_t)q->control, 64, q->cmr->lkey};
    struct ibv_recv_wr r = {.wr_id = 1, .sg_list = &recv, .num_sge = 1}, *bad_r;
    struct ibv_send_wr s = {.wr_id = 2, .sg_list = &send, .num_sge = 1,
                           .opcode = IBV_WR_SEND, .send_flags = IBV_SEND_SIGNALED}, *bad_s;
    unsigned done = 0;
    uint64_t limit = now_ms(NULL) + 10000;
    if (in_len > MAX_BYTES || out_len > MAX_BYTES || (in_len && out_len)) return 0;
    if (in_len) memcpy(q->tx, in, in_len);
    nvmeof_wr16(sqe + 2, ++q->cid);
    nvmeof_sgl_set_keyed((nvmeof_sgl*)(sqe + 24),
        in_len ? (uintptr_t)q->tx : out_len ? (uintptr_t)q->rx : 0,
        in_len + out_len, in_len ? q->txmr->rkey : out_len ? q->rxmr->rkey : 0);
    memcpy(q->control, sqe, 64);
    if (ibv_post_recv(q->id->qp, &r, &bad_r) || ibv_post_send(q->id->qp, &s, &bad_s)) return 0;
    while (done != 3) {
        struct ibv_wc wc;
        int n = ibv_poll_cq(q->cq, 1, &wc);
        if (n < 0 || now_ms(NULL) >= limit) return 0;
        if (!n) { usleep(100); continue; }
        if (wc.status != IBV_WC_SUCCESS || (wc.wr_id != 1 && wc.wr_id != 2) ||
            (done & wc.wr_id) || (wc.wr_id == 1 && wc.byte_len != 16)) return 0;
        done |= (unsigned)wc.wr_id;
    }
    memcpy(cqe, q->control + 64, 16);
    if (!rdhostResponse(cqe, 16, q->cid, q->qid)) return 0;
    if (rdhostStatus(cqe)) {
        fprintf(stderr, "qid=%u opc=%02x NVMe status=%03x\n", q->qid, sqe[0], rdhostStatus(cqe));
    } else if (out_len) memcpy(out, q->rx, out_len);
    return 1;
}

static int command(nvmeof_rdma_host* host, uint8_t opc, uint32_t nsid, uint64_t cdw10,
                   uint32_t cdw12, const void* in, uint32_t ilen, void* out, uint32_t olen)
{
    uint8_t sqe[64], cqe[16];
    rdhostCommand(sqe, opc, nsid, cdw10, cdw12);
    return host->exchange(host->context, sqe, in, ilen, out, olen, cqe) && !rdhostStatus(cqe);
}
static void close_queue(struct queue* q)
{
    if (q->id && q->id->qp) {
        rdma_disconnect(q->id);
        rdma_destroy_qp(q->id);
    }
    if (q->rxmr) ibv_dereg_mr(q->rxmr);
    if (q->txmr) ibv_dereg_mr(q->txmr);
    if (q->cmr) ibv_dereg_mr(q->cmr);
    if (q->cq) ibv_destroy_cq(q->cq);
    if (q->pd) ibv_dealloc_pd(q->pd);
    if (q->id) rdma_destroy_id(q->id);
    if (q->ec) rdma_destroy_event_channel(q->ec);
}

#define REQUIRE(expr) do { if (!(expr)) { fprintf(stderr, "failed at line %d: %s (%s)\n", \
    __LINE__, #expr, strerror(errno)); goto done; } } while (0)
int main(int argc, char** argv)
{
    static struct queue admin = {.depth = 16}, io = {.qid = 1, .depth = 16};
    static const uint8_t uuid[16] = {0x75,0xc1,0x26,0xbb,0x1c,0xc9,0x45,0xe3,
                                     0x9a,0xcc,0xa6,0x40,0x89,0xda,0,0x24};
    static uint8_t write_buf[MAX_BYTES], read_buf[MAX_BYTES], identify[4096];
    nvmeof_rdma_host a = {&admin, exchange, now_ms, pause_ms}, i = {&io, exchange, now_ms, pause_ms};
    struct sockaddr_in peer = {.sin_family = AF_INET, .sin_port = htons(4497)};
    uint16_t cntlid = 0;
    int rc = 1;
    if (argc != 3 || strcmp(argv[2], "--write-scratch") || inet_pton(AF_INET, argv[1], &peer.sin_addr) != 1) {
        fprintf(stderr, "usage: rdma_host_interop TARGET_IPV4 --write-scratch\n");
        return 2;
    }
    REQUIRE(open_queue(&admin, &peer, 0));
    REQUIRE(rdhostConnect(&a, 0, admin.depth, &cntlid, uuid, TEST_NQN, HOST_NQN));
    REQUIRE(rdhostEnable(&a, &io.depth));
    REQUIRE(command(&a, NVMEOF_OPC_IDENTIFY, 0, 1, 0, NULL, 0, identify, 4096));
    REQUIRE(nvmeof_rd16(identify + NVMEOF_ID_CTRL_OFF_CNTLID) == cntlid);
    REQUIRE(nvmeof_rd32(identify + NVMEOF_ID_CTRL_OFF_SGLS) & NVMEOF_CTRL_SGLS_KEYED);
    REQUIRE(command(&a, NVMEOF_OPC_IDENTIFY, 1, 0, 0, NULL, 0, identify, 4096));
    REQUIRE(nvmeof_rd64(identify) == 4096 && identify[26] == 0 && identify[130] == 12);
    REQUIRE(command(&a, NVMEOF_OPC_IDENTIFY, 1, 3, 0, NULL, 0, identify, 4096));
    REQUIRE(open_queue(&io, &peer, cntlid));
    REQUIRE(rdhostConnect(&i, 1, io.depth, &cntlid, uuid, TEST_NQN, HOST_NQN));
    for (unsigned j = 0; j < sizeof(write_buf); ++j) write_buf[j] = (uint8_t)(j * 13u + (j >> 8) + 97u);
    REQUIRE(command(&i, NVMEOF_OPC_WRITE, 1, 16, (1u << 30) | 15, write_buf, MAX_BYTES, NULL, 0));
    REQUIRE(command(&i, NVMEOF_OPC_FLUSH, 1, 0, 0, NULL, 0, NULL, 0));
    REQUIRE(command(&i, NVMEOF_OPC_READ, 1, 16, 15, NULL, 0, read_buf, MAX_BYTES));
    REQUIRE(!memcmp(write_buf, read_buf, MAX_BYTES));
    REQUIRE(command(&a, NVMEOF_OPC_KEEP_ALIVE, 0, 0, 0, NULL, 0, NULL, 0));
    printf("PASS cntlid=%u admin_depth=%u io_depth=%u NSID=1 4096x4096 keyed 64KiB FUA/flush/read/keepalive\n",
           cntlid, admin.depth, io.depth);
    rc = 0;
done:
    close_queue(&io);
    close_queue(&admin);
    return rc;
}
