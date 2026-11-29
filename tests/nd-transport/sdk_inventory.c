// SPDX-License-Identifier: Apache-2.0
// Independent test oracle. Build against the original Microsoft headers and ndutil.
#define WIN32_LEAN_AND_MEAN
#define INITGUID
#include <winsock2.h>
#include <ws2tcpip.h>
#include <ndsupport.h>
#include <stdio.h>
#include <stdlib.h>

static int print_adapter(const SOCKET_ADDRESS *entry) {
    IND2Adapter *adapter = NULL;
    ND2_ADAPTER_INFO info = {0};
    ULONG bytes = sizeof(info);
    char ip[INET6_ADDRSTRLEN];
    const SOCKADDR *sa = entry->lpSockaddr;
    info.InfoVersion = ND_VERSION_2;
    HRESULT hr = NdOpenAdapter(&IID_IND2Adapter, sa, entry->iSockaddrLength, (void **)&adapter);
    if (FAILED(hr)) return 1;
    hr = adapter->lpVtbl->Query(adapter, &info, &bytes);
    adapter->lpVtbl->Release(adapter);
    if (FAILED(hr) || bytes != sizeof(info)) return 1;
    if (sa->sa_family == AF_INET) {
        const SOCKADDR_IN *v4 = (const SOCKADDR_IN *)sa;
        if (!InetNtopA(AF_INET, &v4->sin_addr, ip, sizeof(ip))) return 1;
        printf("%s\n", ip);
    } else if (sa->sa_family == AF_INET6) {
        const SOCKADDR_IN6 *v6 = (const SOCKADDR_IN6 *)sa;
        if (!InetNtopA(AF_INET6, &v6->sin6_addr, ip, sizeof(ip))) return 1;
        if (v6->sin6_scope_id) printf("[%s%%%lu]\n", ip, v6->sin6_scope_id);
        else printf("[%s]\n", ip);
    } else {
        return 1;
    }
    printf("AdapterId %016llx\n", (unsigned long long)info.AdapterId);
#define FIELD(name) printf(#name " %llu\n", (unsigned long long)info.name)
    FIELD(InfoVersion); FIELD(VendorId); FIELD(DeviceId);
    FIELD(MaxRegistrationSize); FIELD(MaxWindowSize);
    FIELD(MaxInitiatorSge); FIELD(MaxReceiveSge); FIELD(MaxReadSge);
    FIELD(MaxTransferLength); FIELD(MaxInlineDataSize);
    FIELD(MaxInboundReadLimit); FIELD(MaxOutboundReadLimit);
    FIELD(MaxReceiveQueueDepth); FIELD(MaxInitiatorQueueDepth);
    FIELD(MaxSharedReceiveQueueDepth); FIELD(MaxCompletionQueueDepth);
    FIELD(InlineRequestThreshold); FIELD(LargeRequestThreshold);
    FIELD(MaxCallerData); FIELD(MaxCalleeData); FIELD(AdapterFlags);
#undef FIELD
    return 0;
}

int main(void) {
    WSADATA wsa;
    SIZE_T bytes = 0;
    SOCKET_ADDRESS_LIST *list = NULL;
    const DWORD flags = ND_QUERY_EXCLUDE_NDv1_ADDRESSES;
    if (WSAStartup(MAKEWORD(2, 2), &wsa)) return 1;
    if (FAILED(NdStartup())) { WSACleanup(); return 1; }
    int rc = 1;
    HRESULT hr = NdQueryAddressList(flags, NULL, &bytes);
    if (hr != ND_SUCCESS && hr != ND_BUFFER_OVERFLOW) goto done;
    if (!bytes) { rc = 0; goto done; }
    list = calloc(1, bytes);
    if (!list || FAILED(NdQueryAddressList(flags, list, &bytes))) goto done;
    for (int i = 0; i < list->iAddressCount; ++i) {
        if (print_adapter(&list->Address[i])) goto done;
    }
    rc = 0;
done:
    free(list);
    NdCleanup();
    WSACleanup();
    return rc;
}
