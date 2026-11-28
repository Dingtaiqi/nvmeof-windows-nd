// SPDX-FileCopyrightText: 2026 Dingtaiqi
// SPDX-License-Identifier: Apache-2.0
// In-process, single-threaded simulation for F5's -simconnect self-test.
// Included after the F5 command handlers so both sides use the same code as
// the regular executable. No Winsock provider registration or OS handles.
#pragma once
#include <deque>
#include <functional>

namespace f5sim {

struct Region {
    std::vector<uint8_t> storage;
    Device device;
    uint32_t remoteToken;
    Region(uint32_t localToken, uint32_t remoteToken) : storage(kRegionBytes), remoteToken(remoteToken) {
        device.reg = storage.data();
        device.regSize = storage.size();
        device.lkey = localToken;
        device.rkey = ndWireKey(remoteToken);
    }

    bool contains(uint64_t address, size_t bytes) const {
        const auto base = reinterpret_cast<uintptr_t>(storage.data());
        return address >= base && address - base <= storage.size() &&
               bytes <= storage.size() - static_cast<size_t>(address - base);
    }
};

// A single posted receive is enough for this serial request/response test.
// Both the local SGE and the remote key/address must belong to the link.
class Endpoint final : public IND2QueuePair, public IND2CompletionQueue {
public:
    explicit Endpoint(Region& region, uint16_t qid) : region(region) {
        queue.dev = &region.device;
        queue.qp = this;
        queue.cq = this;
        queue.qid = qid;
    }
    Queue queue;
    Endpoint* peer = nullptr;
    std::function<bool()> dispatch;
    bool idle() const {
        return results.empty() && queue.readyNext == queue.readyCount && queue.stashCount == 0;
    }

    STDMETHODIMP QueryInterface(REFIID, void** out) override { *out = nullptr; return E_NOINTERFACE; }
    STDMETHODIMP_(ULONG) AddRef() override { return 2; }
    STDMETHODIMP_(ULONG) Release() override { return 1; }
    STDMETHODIMP CancelOverlappedRequests() override { return E_NOTIMPL; }
    STDMETHODIMP GetOverlappedResult(OVERLAPPED*, BOOL) override { return E_NOTIMPL; }
    STDMETHODIMP GetNotifyAffinity(USHORT*, KAFFINITY*) override { return E_NOTIMPL; }
    STDMETHODIMP Resize(ULONG) override { return E_NOTIMPL; }
    STDMETHODIMP Notify(ULONG, OVERLAPPED*) override { return E_NOTIMPL; }
    STDMETHODIMP Flush() override { return E_NOTIMPL; }
    STDMETHODIMP Bind(void*, IUnknown*, IUnknown*, const void*, SIZE_T, ULONG) override { return E_NOTIMPL; }
    STDMETHODIMP Invalidate(void*, IUnknown*, ULONG) override { return E_NOTIMPL; }
    STDMETHODIMP_(ULONG) GetResults(ND2_RESULT* out, ULONG capacity) override {
        ULONG count = 0;
        while (count < capacity && !results.empty()) {
            out[count++] = results.front();
            results.pop_front();
        }
        return count;
    }
    STDMETHODIMP Receive(void* ctx, const ND2_SGE* s, ULONG count) override {
        if (!valid(s, count) || posted.Buffer) return E_INVALIDARG;
        posted = *s;
        recvContext = ctx;
        return ND_SUCCESS;
    }
    STDMETHODIMP Send(void* ctx, const ND2_SGE* s, ULONG count, ULONG) override {
        if (!peer || !peer->posted.Buffer) return ND_CONNECTION_INVALID;
        if (!valid(s, count) || s->BufferLength > peer->posted.BufferLength) return E_INVALIDARG;
        memcpy(peer->posted.Buffer, s->Buffer, s->BufferLength);
        peer->post(peer->recvContext, Nd2RequestTypeReceive, s->BufferLength);
        peer->posted = {};
        post(ctx, Nd2RequestTypeSend, s->BufferLength);
        // Only a host SEND drives the simulated target event loop.
        return dispatch && !dispatch() ? E_FAIL : ND_SUCCESS;
    }
    STDMETHODIMP Read(void* ctx, const ND2_SGE* s, ULONG count, UINT64 addr, UINT32 key, ULONG) override {
        return move(ctx, s, count, addr, key, Nd2RequestTypeRead);
    }
    STDMETHODIMP Write(void* ctx, const ND2_SGE* s, ULONG count, UINT64 addr, UINT32 key, ULONG) override {
        return move(ctx, s, count, addr, key, Nd2RequestTypeWrite);
    }

private:
    Region& region;
    ND2_SGE posted{};
    void* recvContext = nullptr;
    std::deque<ND2_RESULT> results;

    bool valid(const ND2_SGE* s, ULONG count) const {
        return count == 1 && s && s->MemoryRegionToken == region.device.lkey &&
               region.contains(reinterpret_cast<uintptr_t>(s->Buffer), s->BufferLength);
    }
    void post(void* ctx, ND2_REQUEST_TYPE type, ULONG bytes) {
        ND2_RESULT r{};
        r.Status = ND_SUCCESS;
        r.RequestContext = ctx;
        r.RequestType = type;
        r.BytesTransferred = bytes;
        results.push_back(r);
    }
    HRESULT move(void* ctx, const ND2_SGE* s, ULONG count, UINT64 addr, UINT32 key, ND2_REQUEST_TYPE type) {
        if (!peer || !valid(s, count) || key != peer->region.remoteToken ||
            !peer->region.contains(addr, s->BufferLength)) return ND_ACCESS_VIOLATION;
        void* remote = reinterpret_cast<void*>(static_cast<uintptr_t>(addr));
        if (type == Nd2RequestTypeRead) memcpy(s->Buffer, remote, s->BufferLength);
        else memcpy(remote, s->Buffer, s->BufferLength);
        post(ctx, type, type == Nd2RequestTypeRead ? s->BufferLength : 0);
        return ND_SUCCESS;
    }
};

// Both sides of one connector exchange share this state. Progress is driven
// synchronously by the test. Accept uses Queue::acceptChecked from the ND path.
struct Link final : IND2Connector {
    Endpoint host, target;
    Region& hostRegion;
    Region& targetRegion;
    F5State& state;
    uint16_t qid;
    enum class Phase { idle, requested, accepted, active, rejected };
    Phase phase = Phase::idle;
    nvmeof_rdma_request_pd request{};
    nvmeof_rdma_accept_pd reply{};

    Link(Region& h, Region& t, F5State& st, uint16_t id) :
        host(h, id), target(t, id), hostRegion(h), targetRegion(t), state(st), qid(id) {
        host.queue.conn = target.queue.conn = this;
    }

    STDMETHODIMP QueryInterface(REFIID, void** out) override { *out = nullptr; return E_NOINTERFACE; }
    STDMETHODIMP_(ULONG) AddRef() override { return 2; }
    STDMETHODIMP_(ULONG) Release() override { return 1; }
    STDMETHODIMP CancelOverlappedRequests() override { return E_NOTIMPL; }
    STDMETHODIMP GetOverlappedResult(OVERLAPPED*, BOOL) override {
        if (phase == Phase::accepted) return ND_SUCCESS;
        if (phase == Phase::rejected) return ND_CONNECTION_REFUSED;
        return phase == Phase::requested ? ND_PENDING : ND_CONNECTION_INVALID;
    }
    STDMETHODIMP Bind(const sockaddr*, ULONG) override { return E_NOTIMPL; }
    STDMETHODIMP GetLocalAddress(sockaddr*, ULONG*) override { return E_NOTIMPL; }
    STDMETHODIMP GetPeerAddress(sockaddr*, ULONG*) override { return E_NOTIMPL; }
    STDMETHODIMP GetReadLimits(ULONG*, ULONG*) override { return E_NOTIMPL; }
    STDMETHODIMP NotifyDisconnect(OVERLAPPED*) override { return E_NOTIMPL; }
    STDMETHODIMP Connect(IUnknown* qp, const sockaddr*, ULONG, ULONG, ULONG,
                         const void* data, ULONG len, OVERLAPPED*) override {
        if (phase != Phase::idle || qp != host.queue.qp || !data || len != sizeof(request)) return E_INVALIDARG;
        memcpy(&request, data, len);
        phase = Phase::requested;
        return ND_PENDING;
    }
    STDMETHODIMP GetPrivateData(void* data, ULONG* len) override {
        if (phase != Phase::requested && phase != Phase::accepted) return ND_INVALID_DEVICE_STATE;
        bool incoming = phase == Phase::requested;
        ULONG needed = incoming ? sizeof(request) : sizeof(reply);
        ULONG capacity = *len;
        *len = needed;
        if (!data || capacity < needed) return ND_BUFFER_OVERFLOW;
        if (incoming) memcpy(data, &request, needed);
        else memcpy(data, &reply, needed);
        return ND_SUCCESS;
    }
    STDMETHODIMP Accept(IUnknown* qp, ULONG, ULONG, const void* data, ULONG len, OVERLAPPED*) override {
        if (phase != Phase::requested || qp != target.queue.qp || !data || len != sizeof(reply)) return E_INVALIDARG;
        memcpy(&reply, data, len);
        phase = Phase::accepted;
        return ND_SUCCESS;
    }
    STDMETHODIMP Reject(const void* data, ULONG len) override {
        if (phase != Phase::requested || !data || len != sizeof(nvmeof_rdma_reject_pd)) return E_INVALIDARG;
        phase = Phase::rejected;
        return ND_SUCCESS;
    }
    STDMETHODIMP CompleteConnect(OVERLAPPED*) override {
        if (phase != Phase::accepted) return ND_INVALID_DEVICE_STATE;
        host.peer = &target;
        target.peer = &host;
        phase = Phase::active;
        return ND_SUCCESS;
    }
    STDMETHODIMP Disconnect(OVERLAPPED*) override {
        if (phase != Phase::active) return ND_CONNECTION_INVALID;
        host.peer = target.peer = nullptr;
        phase = Phase::idle;
        return ND_SUCCESS;
    }

    bool connect(uint16_t controller, const nvmeof_rdma_request_pd* remote = nullptr) {
        nvmeof_rdma_request_pd pd{};
        if (remote) pd = *remote;
        else nvmeof_rdma_fill_req(&pd, qid, kSqDepth, controller);
        if (pd.qid != qid || pd.cntlid != controller) return false;
        if (qid && (qid > state.ioQueuesGranted || controller != state.cntlid)) return false;
        const size_t off = qid ? kIoCapOff : kAdminCapOff;
        void* ctx = qid ? CTX_IO_CAP(0, 0) : reinterpret_cast<void*>(CTX_ADMIN_CAP_BASE);
        if (!target.queue.postReceive(targetRegion.device.region(off), 64, ctx)) return false;
        sockaddr_in loop{};
        loop.sin_family = AF_INET;
        loop.sin_addr.s_addr = htonl(INADDR_LOOPBACK);
        if (host.queue.conn->Connect(host.queue.qp, reinterpret_cast<const sockaddr*>(&loop), sizeof(loop),
                                     kReadLimit, kReadLimit, &pd, sizeof(pd), &host.queue.ov) != ND_PENDING) return false;
        uint16_t claimed = 0;
        if (target.queue.acceptChecked(kSqDepth, &claimed, nullptr) != 0 || claimed != qid) return false;
        nvmeof_rdma_accept_pd acc{};
        ULONG size = sizeof(acc);
        if (host.queue.conn->GetOverlappedResult(&host.queue.ov, FALSE) != ND_SUCCESS ||
            host.queue.conn->GetPrivateData(&acc, &size) != ND_SUCCESS || size != sizeof(acc) ||
            acc.recfmt != 0 || acc.crqsize != kSqDepth ||
            host.queue.conn->CompleteConnect(&host.queue.ov) != ND_SUCCESS) return false;
        host.dispatch = [this, ctx]() {
            ND2_RESULT r{};
            while (target.queue.poll(&r, true)) {
                if (!ndOk(r.Status)) return false;
                if (r.RequestType == Nd2RequestTypeReceive && r.RequestContext == ctx && r.BytesTransferred == 64) {
                    bool ok = qid ? targetIo(target.queue, targetRegion.device, state, 0, 0)
                                  : targetAdmin(target.queue, targetRegion.device, state, 0);
                    if (!ok) return false;
                } else if (qid && r.RequestContext == CTX_IO_DATA(0, 0)) {
                    if (!targetIoComplete(target.queue, targetRegion.device, state, 0, 0, r.Status)) return false;
                } else if (r.RequestType != Nd2RequestTypeSend) {
                    return false;
                }
            }
            return true;
        };
        return true;
    }
    bool command(uint8_t* cap, uint16_t cid, Completion& result) {
        bool ok = submitCommand(host.queue, hostRegion.device, cap, &result, 100) &&
                  result.cid == cid && statusOk(result.status);
        if (!ok) fprintf(stderr, "simconnect: QID %u opcode 0x%02X CID %u failed (reply CID %u, status 0x%04X)\n",
                         qid, cap[0], cid, result.cid, result.status);
        return ok;
    }
    bool fabricsConnect(uint16_t& cid, uint16_t& controller) {
        if (!connect(qid ? controller : 0)) return false;
        uint8_t* data = hostRegion.device.region(kConnectOff);
        memset(data, 0, NVMEOF_CONNECT_DATA_SIZE);
        for (int i = 0; i < 16; ++i) data[i] = static_cast<uint8_t>(i + 1);
        nvmeof_wr16(data + 16, qid ? controller : NVMEOF_CNTLID_DYNAMIC);
        strcpy_s(reinterpret_cast<char*>(data + 256), 256, state.subnqn);
        strcpy_s(reinterpret_cast<char*>(data + 512), 256, "nqn.2026-11.local.f5sim:host");
        uint8_t cap[64];
        fabricHeader(cap, NVMEOF_OPC_FABRICS, ++cid, NVMEOF_FCTYPE_CONNECT);
        nvmeof_wr16(cap + 42, qid);
        nvmeof_wr16(cap + 44, kSqSize);
        nvmeof_wr32(cap + 48, NVMEOF_KATO_DEFAULT);
        nvmeof_sgl_set_keyed(reinterpret_cast<nvmeof_sgl*>(cap + 24), reinterpret_cast<uintptr_t>(data),
                             NVMEOF_CONNECT_DATA_SIZE, hostRegion.device.rkey);
        Completion result{};
        if (!command(cap, cid, result)) return false;
        if (!qid) controller = static_cast<uint16_t>(result.result);
        return controller != 0 && controller != NVMEOF_CNTLID_DYNAMIC;
    }
};

static bool session(Region& host, Region& target, bool writeFirst, const std::vector<uint8_t>& expected) {
    F5State state{};
    Link admin(host, target, state, 0), io(host, target, state, 1);
    uint16_t cid = 0, controller = 0;
    uint8_t cap[64];
    Completion result{};
    if (!admin.fabricsConnect(cid, controller)) return false;
    fabricHeader(cap, NVMEOF_OPC_FABRICS, ++cid, NVMEOF_FCTYPE_PROPERTY_SET);
    nvmeof_wr32(cap + 44, NVMEOF_PROP_CC);
    nvmeof_wr32(cap + 48, NVMEOF_CC_EN);
    if (!admin.command(cap, cid, result) || !state.enabled) return false;

    auto keyed = [&](uint8_t* buf, uint32_t len) {
        nvmeof_sgl_set_keyed(reinterpret_cast<nvmeof_sgl*>(cap + 24), reinterpret_cast<uintptr_t>(buf),
                             len, host.device.rkey);
    };
    auto identify = [&](uint8_t cns, uint32_t nsid) {
        fabricHeader(cap, NVMEOF_OPC_IDENTIFY, ++cid, 0);
        nvmeof_wr32(cap + 4, nsid);
        cap[40] = cns;
        uint8_t* id = host.device.region(kIdOff);
        memset(id, 0, NVMEOF_IDENTIFY_SIZE);
        keyed(id, NVMEOF_IDENTIFY_SIZE);
        return admin.command(cap, cid, result);
    };
    if (!identify(NVMEOF_ID_CNS_CTRL, 0) ||
        nvmeof_rd16(host.device.region(kIdOff + NVMEOF_ID_CTRL_OFF_CNTLID)) != state.cntlid) return false;
    if (!identify(NVMEOF_ID_CNS_NS_ACTIVE_LIST, 0)) return false;
    const uint32_t nsid = nvmeof_rd32(host.device.region(kIdOff));
    if (nsid != 1 || !identify(NVMEOF_ID_CNS_NS, nsid)) return false;
    uint64_t blocks = 0;
    uint32_t bs = 0;
    if (!nvmeof_rdma_ns_geometry(host.device.region(kIdOff), &blocks, &bs) || bs != kBlockSize ||
        blocks != kNsBlocks) return false;
    fabricHeader(cap, NVMEOF_OPC_SET_FEATURES, ++cid, 0);
    nvmeof_wr32(cap + 40, NVMEOF_FID_NUM_QUEUES);
    if (!admin.command(cap, cid, result) || nvmeof_queue_pairs(static_cast<uint32_t>(result.result)) != 1 ||
        !io.fabricsConnect(cid, controller)) return false;

    const uint32_t size = static_cast<uint32_t>(expected.size());
    uint8_t* buffer = host.device.region(kXferOff);
    auto transfer = [&](uint8_t opcode) {
        fabricHeader(cap, opcode, ++cid, 0);
        nvmeof_wr32(cap + 4, nsid);
        nvmeof_wr64(cap + 40, 17);
        nvmeof_wr32(cap + 48, size / bs - 1);
        keyed(buffer, size);
        return io.command(cap, cid, result);
    };
    if (writeFirst) {
        memcpy(buffer, expected.data(), size);
        if (!transfer(NVMEOF_OPC_WRITE) || memcmp(target.device.region(kNsOff + 17 * bs), expected.data(), size)) return false;
        fabricHeader(cap, NVMEOF_OPC_FLUSH, ++cid, 0);
        nvmeof_wr32(cap + 4, nsid);
        if (!io.command(cap, cid, result) || state.flushes != 1) return false;
    }
    memset(buffer, 0, size);
    if (!transfer(NVMEOF_OPC_READ) || memcmp(buffer, expected.data(), size)) return false;
    fabricHeader(cap, NVMEOF_OPC_FABRICS, ++cid, NVMEOF_FCTYPE_PROPERTY_SET);
    nvmeof_wr32(cap + 44, NVMEOF_PROP_CC);
    if (!admin.command(cap, cid, result) || !state.disabledByHost) return false;
    return admin.host.idle() && admin.target.idle() && io.host.idle() && io.target.idle() &&
           io.host.queue.conn->Disconnect(&io.host.queue.ov) == ND_SUCCESS &&
           admin.host.queue.conn->Disconnect(&admin.host.queue.ov) == ND_SUCCESS;
}

static bool checkRejectedConnect(Region& host, Region& target) {
    F5State state{};
    Link admin(host, target, state, 0);
    nvmeof_rdma_request_pd pd{};
    nvmeof_rdma_fill_req(&pd, 0, kSqDepth, 0);
    pd.recfmt = 1; // The target supports format zero.
    sockaddr_in local{};
    local.sin_family = AF_INET;
    local.sin_addr.s_addr = htonl(INADDR_LOOPBACK);
    uint16_t reason = 0;
    return admin.host.queue.conn->Connect(admin.host.queue.qp, reinterpret_cast<const sockaddr*>(&local),
               sizeof(local), kReadLimit, kReadLimit, &pd, sizeof(pd), &admin.host.queue.ov) == ND_PENDING &&
           admin.target.queue.acceptChecked(kSqDepth, nullptr, &reason) == 1 &&
           reason == NVMEOF_RDMA_ERROR_INVALID_RECFMT &&
           admin.host.queue.conn->GetOverlappedResult(&admin.host.queue.ov, FALSE) == ND_CONNECTION_REFUSED &&
           admin.host.queue.conn->CompleteConnect(&admin.host.queue.ov) == ND_INVALID_DEVICE_STATE;
}

static int run() {
    Region host(0x12345678, 0x34812567), target(0x13579bdf, 0x5f21ac48);
    std::vector<uint8_t> expected(64 * 1024);
    for (size_t i = 0; i < expected.size(); ++i) expected[i] = static_cast<uint8_t>((i * 17) ^ (i >> 8));
    printf("F5 in-process NetworkDirect simulation (RAM namespace)\n");
    if (!checkRejectedConnect(host, target) || !session(host, target, true, expected) ||
        !session(host, target, false, expected)) {
        fprintf(stderr, "Simulated connection FAILED\n");
        return 1;
    }
    printf("PASS: unsupported CM format rejected, two simulated controller sessions, admin and I/O Connect, Identify, "
           "64 KiB write, Flush, readback and readback after reconnect\n");
    return 0;
}
} // namespace f5sim
