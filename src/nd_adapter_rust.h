// SPDX-License-Identifier: Apache-2.0
#pragma once
#include <stddef.h>

#ifdef __cplusplus
extern "C" {
#endif

// The caller retains its live IND2Adapter throughout either call.
int f5_nd_registration_fits(void* adapter, size_t regionBytes);
void f5_nd_describe_window(void* adapter, size_t windowBytes);

#ifdef __cplusplus
}
#endif
