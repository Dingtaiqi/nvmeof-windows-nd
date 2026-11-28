// SPDX-License-Identifier: Apache-2.0
// Hardware-free Windows interop endpoint. Only the fixture transport uses
// this loopback stream. Normal -target connections use the NetworkDirect QP.
#pragma once
namespace f5sim {
static bool peerBytes(SOCKET s, void* buf, size_t bytes, bool sending) {
    char* p = static_cast<char*>(buf);
    while (bytes) {
        int n = sending ? send(s, p, (int)bytes, 0) : recv(s, p, (int)bytes, 0);
        if (n <= 0) return false;
        bytes -= n; p += n;
    }
    return true;
}
static bool peerConnect(SOCKET s, Link& link) {
    nvmeof_rdma_request_pd pd{};
    DWORD timeout = 10000;
    int on = 1;
    if (setsockopt(s, SOL_SOCKET, SO_RCVTIMEO, (char*)&timeout, sizeof(timeout)) ||
        setsockopt(s, SOL_SOCKET, SO_SNDTIMEO, (char*)&timeout, sizeof(timeout)) ||
        setsockopt(s, IPPROTO_TCP, TCP_NODELAY, (char*)&on, sizeof(on))) return false;
    return peerBytes(s, &pd, sizeof(pd), false) &&
           link.connect(link.qid ? link.state.cntlid : 0, &pd) &&
           peerBytes(s, &link.reply, sizeof(link.reply), true);
}
static bool peerCommand(SOCKET s, Link& link) {
    uint8_t cap[64];
    if (!peerBytes(s, cap, sizeof(cap), false)) return false;
    const uint32_t len = nvmeof_rd32(cap + 32) & 0xffffffu;
    // Only the capsule and its declared payload cross the stream. Peer virtual
    // addresses and keys stay within the process/PD that owns them.
    if (len > 65536 || cap[39] != 0x40 || nvmeof_rd64(cap + 24) || nvmeof_rd32(cap + 35)) return false;
    bool input = (link.qid && (cap[0] == NVMEOF_OPC_WRITE || cap[0] == NVMEOF_OPC_DSM)) || (cap[0] == NVMEOF_OPC_FABRICS && cap[4] == NVMEOF_FCTYPE_CONNECT);
    if (len && !input && cap[0] != NVMEOF_OPC_READ && cap[0] != NVMEOF_OPC_IDENTIFY) return false;
    uint8_t* data = link.hostRegion.device.region(kXferOff);
    if (input && !peerBytes(s, data, len, false)) return false;
    if (len) nvmeof_sgl_set_keyed(reinterpret_cast<nvmeof_sgl*>(cap + 24),
                                  reinterpret_cast<uintptr_t>(data), len, link.hostRegion.device.rkey);
    Completion c{};
    if (!submitCommand(link.host.queue, link.hostRegion.device, cap, &c, kWaitMs)) return false;
    if (!peerBytes(s, link.hostRegion.device.region(kRespInOff), 16, true)) return false;
    return input || !statusOk(c.status) || peerBytes(s, data, len, true);
}
static void peerSession(SOCKET listener, SOCKET adminSocket, Region& host, Region& target) {
    F5State state{};
    Link admin(host, target, state, 0), io(host, target, state, 1);
    SOCKET ioSocket = INVALID_SOCKET;
    if (!peerConnect(adminSocket, admin)) return;
    for (;;) {
        fd_set fds;
        FD_ZERO(&fds);
        FD_SET(adminSocket, &fds);
        SOCKET other = ioSocket == INVALID_SOCKET ? listener : ioSocket;
        FD_SET(other, &fds);
        if (select(0, &fds, nullptr, nullptr, nullptr) <= 0) break;
        if (FD_ISSET(adminSocket, &fds) && !peerCommand(adminSocket, admin)) break;
        if (!FD_ISSET(other, &fds)) continue;
        if (other == listener) {
            ioSocket = accept(listener, nullptr, nullptr);
            if (ioSocket == INVALID_SOCKET || !peerConnect(ioSocket, io)) break;
        } else if (!peerCommand(ioSocket, io)) break;
    }
    if (ioSocket != INVALID_SOCKET) closesocket(ioSocket);
    printf("Windows peer session: connects=%d reads=%llu bytes writes=%llu bytes flushes=%d\n",
           state.connects, (unsigned long long)state.bytesRead, (unsigned long long)state.bytesWritten, state.flushes);
    fflush(stdout);
}
static int servePeer(const char* portText, const char* file) {
    char* end = nullptr;
    long port = strtol(portText, &end, 10);
    if (!*portText || *end || port < 1 || port > 65535) return 2;
    WSADATA wsa{};
    if (WSAStartup(MAKEWORD(2,2), &wsa)) return 1;
    SOCKET server = socket(AF_INET, SOCK_STREAM, IPPROTO_TCP);
    sockaddr_in addr{};
    addr.sin_family = AF_INET;
    addr.sin_addr.s_addr = htonl(INADDR_LOOPBACK);
    addr.sin_port = htons((USHORT)port);
    BOOL exclusive = TRUE;
    Region host(0x12345678,0x34812567), target(0x13579bdf,0x5f21ac48);
    g_nsFile = file;
    if (server != INVALID_SOCKET &&
        !setsockopt(server, SOL_SOCKET, SO_EXCLUSIVEADDRUSE, (char*)&exclusive, sizeof(exclusive)) &&
        !bind(server, reinterpret_cast<const sockaddr*>(&addr), sizeof(addr)) && !listen(server, 2) &&
        nsFileOpen(target.device, file)) {
        printf("Test provider listening on 127.0.0.1:%ld, data file %s\n", port, file);
        fflush(stdout);
        for (;;) {
            SOCKET s = accept(server, nullptr, nullptr);
            if (s == INVALID_SOCKET) break;
            peerSession(server, s, host, target);
            closesocket(s);
        }
    }
    if (g_nsHandle != INVALID_HANDLE_VALUE) CloseHandle(g_nsHandle);
    if (server != INVALID_SOCKET) closesocket(server);
    WSACleanup();
    return 1; // accept loop stopped unexpectedly
}
} // namespace f5sim
