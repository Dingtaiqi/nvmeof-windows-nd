// SPDX-License-Identifier: Apache-2.0
// Exercise the C entry point used by both F5 builds with the SDK's own vtable.
#define WIN32_LEAN_AND_MEAN
#include <winsock2.h>
#include <ndsupport.h>
#include <stdio.h>
#include "../../src/nd_adapter_rust.h"

static const SIZE_T limit = ((SIZE_T)1 << 34) + 123;
static enum { VALID_INFO, FAILED_QUERY, SHORT_INFO } response;

static HRESULT STDMETHODCALLTYPE query(IND2Adapter *adapter, ND2_ADAPTER_INFO *info, ULONG *bytes) {
    (void)adapter;
    if (info->InfoVersion != ND_VERSION_2 || *bytes != sizeof(*info)) return E_UNEXPECTED;
    if (response == FAILED_QUERY) return E_FAIL;
    info->MaxRegistrationSize = limit;
    info->MaxWindowSize = 4096;
    info->MaxInboundReadLimit = 3;
    info->MaxOutboundReadLimit = 8;
    info->AdapterFlags = 0xA9;
    if (response == SHORT_INFO) *bytes = sizeof(*info) - 1;
    return S_OK;
}

int main(void) {
    IND2AdapterVtbl table = { .Query = query };
    IND2Adapter adapter = { &table };
    if (!f5_nd_registration_fits(&adapter, limit)) return 1;
    if (f5_nd_registration_fits(&adapter, limit + 1)) return 2;
    f5_nd_describe_window(&adapter, 4096);
    f5_nd_describe_window(&adapter, 4097);
    // Older providers can still accept Register when Query is unavailable.
    response = FAILED_QUERY;
    f5_nd_describe_window(&adapter, 4097);
    if (!f5_nd_registration_fits(&adapter, limit + 1)) return 3;
    response = SHORT_INFO;
    if (!f5_nd_registration_fits(&adapter, limit + 1)) return 4;
    puts("PASS F5 C caller: exact 64-bit ceiling, excess byte, failed and short Query");
    return 0;
}
