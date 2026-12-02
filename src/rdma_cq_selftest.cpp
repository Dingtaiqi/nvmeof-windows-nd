// SPDX-FileCopyrightText: 2026 Dingtaiqi
// SPDX-License-Identifier: Apache-2.0
// Exercise Queue's completion buffering against the real NetworkDirect ABI.

#include "nvmeof_rdma.h"

namespace {

using nvmeof::Queue;

struct CompletionQueue final : IND2CompletionQueue {
    explicit CompletionQueue(ULONG entries, uintptr_t first = 1) : remaining(entries), next(first) {}

    STDMETHODIMP QueryInterface(REFIID, void** out) override {
        *out = nullptr;
        return E_NOINTERFACE;
    }
    STDMETHODIMP_(ULONG) AddRef() override { return 2; }
    STDMETHODIMP_(ULONG) Release() override { return 1; }
    STDMETHODIMP CancelOverlappedRequests() override { return E_NOTIMPL; }
    STDMETHODIMP GetOverlappedResult(OVERLAPPED*, BOOL) override { return E_NOTIMPL; }
    STDMETHODIMP GetNotifyAffinity(USHORT*, KAFFINITY*) override { return E_NOTIMPL; }
    STDMETHODIMP Resize(ULONG) override { return E_NOTIMPL; }
    STDMETHODIMP Notify(ULONG, OVERLAPPED*) override { return E_NOTIMPL; }

    STDMETHODIMP_(ULONG) GetResults(ND2_RESULT* results, ULONG capacity) override {
        ++calls;
        const ULONG count = capacity < remaining ? capacity : remaining;
        for (ULONG i = 0; i < count; ++i, ++next) {
            auto& r = results[i];
            r.Status = (next % 3 == 0) ? ND_CANCELED : ND_SUCCESS;
            r.BytesTransferred = (next % 2 == 0) ? 64 : 16;
            r.QueuePairContext = this;
            r.RequestContext = reinterpret_cast<void*>(next);
            r.RequestType = (next % 2 == 0) ? Nd2RequestTypeReceive : Nd2RequestTypeSend;
        }
        remaining -= count;
        return count;
    }

    ULONG calls = 0;
    ULONG remaining;
    uintptr_t next;
};

bool matches(const ND2_RESULT& r, const CompletionQueue& cq, uintptr_t id) {
    return r.QueuePairContext == &cq && r.RequestContext == reinterpret_cast<void*>(id) &&
           r.Status == (id % 3 == 0 ? ND_CANCELED : ND_SUCCESS) &&
           r.BytesTransferred == (id % 2 == 0 ? 64u : 16u) &&
           r.RequestType == (id % 2 == 0 ? Nd2RequestTypeReceive : Nd2RequestTypeSend);
}

bool checkBurst(bool batch, ULONG& calls) {
    CompletionQueue cq(64);
    Queue q;
    q.cq = &cq;
    ND2_RESULT r = {};
    for (uintptr_t id = 1; id <= 64; ++id) {
        if (!q.poll(&r, batch) || !matches(r, cq, id)) return false;
    }
    calls = cq.calls;
    return !q.poll(&r, batch) && cq.remaining == 0;
}

bool checkMixedConsumption() {
    CompletionQueue cq(10);
    Queue q;
    q.cq = &cq;
    ND2_RESULT r = {};
    if (!q.poll(&r, true) || !matches(r, cq, 1)) return false;
    // Context matching can skip cached CQEs. They must still be available
    // to their own waits, including CQEs carrying errors.
    if (q.reap(reinterpret_cast<void*>(4), &r, 0) != ND_SUCCESS || !matches(r, cq, 4)) return false;
    if (q.reap(reinterpret_cast<void*>(2), &r, 0) != ND_SUCCESS || !matches(r, cq, 2)) return false;
    if (q.reap(reinterpret_cast<void*>(3), &r, 0) != ND_CANCELED || !matches(r, cq, 3)) return false;
    for (uintptr_t id = 5; id <= 10; ++id) {
        if (!q.poll(&r, id >= 9) || !matches(r, cq, id)) return false;
    }
    return cq.calls == 2 && q.completionsEmpty() && !q.poll(&r, true);
}

bool checkQueueReuse() {
    CompletionQueue previous(4);
    CompletionQueue replacement(1, 101);
    Queue q;
    q.cq = &previous;
    ND2_RESULT r = {};
    if (!q.poll(&r, true) || !matches(r, previous, 1)) return false;
    if (q.reap(reinterpret_cast<void*>(3), &r, 0) != ND_CANCELED || !matches(r, previous, 3)) return false;
    q.destroy();
    if (q.poll(&r, true)) return false;
    q.cq = &replacement;
    return q.reap(nullptr, &r, 0) == ND_SUCCESS && matches(r, replacement, 101) && !q.poll(&r);
}

bool checkFullStash() {
    constexpr ULONG last = (ULONG)Queue::kStashSlots + 1;
    CompletionQueue cq(last);
    Queue q;
    q.cq = &cq;
    ND2_RESULT r{};
    if (q.reap(reinterpret_cast<void*>((uintptr_t)last), &r, 100) != ND_INSUFFICIENT_RESOURCES ||
        cq.remaining != 1) return false;
    for (uintptr_t id = 1; id <= last; ++id) {
        if (!q.poll(&r, true) || !matches(r, cq, id)) return false;
    }
    return !q.poll(&r);
}

bool checkTimeoutPreservesResults() {
    CompletionQueue cq(3);
    Queue q;
    q.cq = &cq;
    ND2_RESULT r{};
    if (q.reap(reinterpret_cast<void*>(9), nullptr, 0) != ND_TIMEOUT || q.completionsEmpty()) return false;
    if (q.reap(reinterpret_cast<void*>(2), nullptr, 0) != ND_SUCCESS) return false;
    if (!q.poll(&r) || !matches(r, cq, 1)) return false;
    return q.reap(nullptr, &r, 0) == ND_CANCELED && matches(r, cq, 3) && q.completionsEmpty();
}

} // namespace

int main() {
    ULONG single = 0, batched = 0;
    if (!checkBurst(false, single) || !checkBurst(true, batched) ||
        single != 64 || batched != 8 || !checkMixedConsumption() || !checkQueueReuse() ||
        !checkFullStash() || !checkTimeoutPreservesResults()) {
        fprintf(stderr, "RDMA completion buffering self-test failed\n");
        return 1;
    }
    printf("64 available CQEs: %lu scalar calls, %lu batched calls\n", single, batched);
    printf("Completion order, contexts, errors, partial batches and queue reuse passed\n");
    return 0;
}
