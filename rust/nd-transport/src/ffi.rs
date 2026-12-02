// SPDX-License-Identifier: Apache-2.0

//! Raw NetworkDirect NDv2 (NDSPI 2.0) FFI for Windows x64 / MSVC.
//!
//! Transcribed from the NetworkDirect SDK 2.0.1 headers `ndspi.h`,
//! `ndsupport.h`, `nddef.h`, and `ndstatus.h`. This is deliberately a raw ABI
//! surface: `repr(C)` objects and vtables in SDK slot order, exact IIDs and
//! status values, and the entry points used by the F5 queues, Send/Receive
//! benchmark and adapter probe. There are no safe wrappers; every call is unsafe and
//! takes the interface pointer explicitly.
//!
//! Native link inputs are the SDK's `ndutil.lib` (the `Nd*` helpers), plus
//! `ws2_32` and `advapi32` (the helper library performs registry lookups).
//! The CLI build script selects the installed SDK. The library-only F5 path
//! borrows existing COM interfaces and needs no SDK helper library.
//!
//! Object pointers obtained from `NdOpenAdapter` / `Create*` are raw interface
//! pointers whose first word is a pointer to the matching `*Vtbl` struct, so
//! `(*adapter).lpVtbl` is the `IND2AdapterVtbl`. Slot `n` is at byte offset
//! `8 * n` on x64.

#![allow(non_snake_case, non_upper_case_globals)]
#![allow(clippy::upper_case_acronyms)] // Preserve Windows SDK type names for ABI checks.
#![allow(non_camel_case_types)]
#![allow(dead_code)]

#[cfg(not(all(windows, target_arch = "x86_64", target_env = "msvc")))]
compile_error!("ffi.rs models the Windows x64-MSVC NetworkDirect NDv2 ABI only");

pub(crate) use core::ffi::c_void;

// ---------------------------------------------------------------------------
// Win32 / ND scalar ABI types
// ---------------------------------------------------------------------------

pub type HRESULT = i32;
pub type BOOL = i32;
pub type ULONG = u32;
pub type DWORD = u32;
pub type USHORT = u16;
pub type UINT16 = u16;
pub type UINT32 = u32;
pub type UINT64 = u64;
pub type INT = i32;
pub type SIZE_T = usize;
pub type ULONG_PTR = usize;
pub type KAFFINITY = usize;
pub type ADDRESS_FAMILY = u16;
pub type HANDLE = *mut c_void;
pub type LPVOID = *mut c_void;
pub type REFIID = *const GUID;

// ---------------------------------------------------------------------------
// GUID and the NDv2 interface IIDs
// ---------------------------------------------------------------------------

#[repr(C)]
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct GUID {
    pub Data1: u32,
    pub Data2: u16,
    pub Data3: u16,
    pub Data4: [u8; 8],
}

// {ABF72719-B016-4A40-A6F7-622791A7044C}
pub const IID_IND2Overlapped: GUID = GUID {
    Data1: 0xABF7_2719,
    Data2: 0xB016,
    Data3: 0x4A40,
    Data4: [0xA6, 0xF7, 0x62, 0x27, 0x91, 0xA7, 0x04, 0x4C],
};

// {20CC445E-64A0-4CBB-AA75-F6A7251FDA9E}
pub const IID_IND2CompletionQueue: GUID = GUID {
    Data1: 0x20CC_445E,
    Data2: 0x64A0,
    Data3: 0x4CBB,
    Data4: [0xAA, 0x75, 0xF6, 0xA7, 0x25, 0x1F, 0xDA, 0x9E],
};

// {55DFEA2F-BC56-4982-8A45-0301BE46C413}
pub const IID_IND2MemoryRegion: GUID = GUID {
    Data1: 0x55DF_EA2F,
    Data2: 0xBC56,
    Data3: 0x4982,
    Data4: [0x8A, 0x45, 0x03, 0x01, 0xBE, 0x46, 0xC4, 0x13],
};

// {EEF2F332-B75D-4063-BCE3-3A0BAD2D02CE}
pub const IID_IND2QueuePair: GUID = GUID {
    Data1: 0xEEF2_F332,
    Data2: 0xB75D,
    Data3: 0x4063,
    Data4: [0xBC, 0xE3, 0x3A, 0x0B, 0xAD, 0x2D, 0x02, 0xCE],
};

// {7DD615C4-6B4C-4866-950C-F3B1D25A5302}
pub const IID_IND2Connector: GUID = GUID {
    Data1: 0x7DD6_15C4,
    Data2: 0x6B4C,
    Data3: 0x4866,
    Data4: [0x95, 0x0C, 0xF3, 0xB1, 0xD2, 0x5A, 0x53, 0x02],
};

// {65D23D83-3A57-4E02-86A4-350165C2D130}
pub const IID_IND2Listener: GUID = GUID {
    Data1: 0x65D2_3D83,
    Data2: 0x3A57,
    Data3: 0x4E02,
    Data4: [0x86, 0xA4, 0x35, 0x01, 0x65, 0xC2, 0xD1, 0x30],
};

// {D89C798C-4823-4D69-846C-DFDCCFF9E5F3}
pub const IID_IND2Adapter: GUID = GUID {
    Data1: 0xD89C_798C,
    Data2: 0x4823,
    Data3: 0x4D69,
    Data4: [0x84, 0x6C, 0xDF, 0xDC, 0xCF, 0xF9, 0xE5, 0xF3],
};

// ---------------------------------------------------------------------------
// ND version, adapter, CQ, MR and OP constants (nddef.h / ndsupport.h)
// ---------------------------------------------------------------------------

pub const ND_VERSION_1: ULONG = 0x0000_0001;
pub const ND_VERSION_2: ULONG = 0x0002_0000;

pub const ND_ADAPTER_FLAG_IN_ORDER_DMA_SUPPORTED: ULONG = 0x0000_0001;
pub const ND_ADAPTER_FLAG_CQ_INTERRUPT_MODERATION_SUPPORTED: ULONG = 0x0000_0004;
pub const ND_ADAPTER_FLAG_MULTI_ENGINE_SUPPORTED: ULONG = 0x0000_0008;
pub const ND_ADAPTER_FLAG_CQ_RESIZE_SUPPORTED: ULONG = 0x0000_0100;
pub const ND_ADAPTER_FLAG_LOOPBACK_CONNECTIONS_SUPPORTED: ULONG = 0x0001_0000;

pub const ND_CQ_NOTIFY_ERRORS: ULONG = 0;
pub const ND_CQ_NOTIFY_ANY: ULONG = 1;
pub const ND_CQ_NOTIFY_SOLICITED: ULONG = 2;

pub const ND_MR_FLAG_ALLOW_LOCAL_WRITE: ULONG = 0x0000_0001;
pub const ND_MR_FLAG_ALLOW_REMOTE_READ: ULONG = 0x0000_0002;
pub const ND_MR_FLAG_ALLOW_REMOTE_WRITE: ULONG = 0x0000_0005;
pub const ND_MR_FLAG_RDMA_READ_SINK: ULONG = 0x0000_0008;
pub const ND_MR_FLAG_DO_NOT_SECURE_VM: ULONG = 0x8000_0000;

pub const ND_OP_FLAG_SILENT_SUCCESS: ULONG = 0x0000_0001;
pub const ND_OP_FLAG_READ_FENCE: ULONG = 0x0000_0002;
pub const ND_OP_FLAG_SEND_AND_SOLICIT_EVENT: ULONG = 0x0000_0004;
pub const ND_OP_FLAG_ALLOW_READ: ULONG = 0x0000_0008;
pub const ND_OP_FLAG_ALLOW_WRITE: ULONG = 0x0000_0010;
pub const ND_OP_FLAG_INLINE: ULONG = 0x0000_0020;

pub const ND_QUERY_EXCLUDE_EMULATOR_ADDRESSES: DWORD = 0x0000_0001;
pub const ND_QUERY_EXCLUDE_NDv1_ADDRESSES: DWORD = 0x0000_0002;
pub const ND_QUERY_EXCLUDE_NDv2_ADDRESSES: DWORD = 0x0000_0004;

// ---------------------------------------------------------------------------
// ND status codes (ndstatus.h)
// ---------------------------------------------------------------------------

pub const ND_SUCCESS: HRESULT = 0x0000_0000;
pub const ND_TIMEOUT: HRESULT = 0x0000_0102;
pub const ND_PENDING: HRESULT = 0x0000_0103;
pub const ND_BUFFER_OVERFLOW: HRESULT = 0x8000_0005u32 as i32;
pub const ND_DEVICE_BUSY: HRESULT = 0x8000_0011u32 as i32;
pub const ND_NO_MORE_ENTRIES: HRESULT = 0x8000_001Au32 as i32;
pub const ND_UNSUCCESSFUL: HRESULT = 0xC000_0001u32 as i32;
pub const ND_ACCESS_VIOLATION: HRESULT = 0xC000_0005u32 as i32;
pub const ND_INVALID_HANDLE: HRESULT = 0xC000_0008u32 as i32;
pub const ND_INVALID_DEVICE_REQUEST: HRESULT = 0xC000_0010u32 as i32;
pub const ND_INVALID_PARAMETER: HRESULT = 0xC000_000Du32 as i32;
pub const ND_NO_MEMORY: HRESULT = 0xC000_0017u32 as i32;
pub const ND_INVALID_PARAMETER_MIX: HRESULT = 0xC000_0030u32 as i32;
pub const ND_DATA_OVERRUN: HRESULT = 0xC000_003Cu32 as i32;
pub const ND_SHARING_VIOLATION: HRESULT = 0xC000_0043u32 as i32;
pub const ND_INSUFFICIENT_RESOURCES: HRESULT = 0xC000_009Au32 as i32;
pub const ND_DEVICE_NOT_READY: HRESULT = 0xC000_00A3u32 as i32;
pub const ND_IO_TIMEOUT: HRESULT = 0xC000_00B5u32 as i32;
pub const ND_NOT_SUPPORTED: HRESULT = 0xC000_00BBu32 as i32;
pub const ND_INTERNAL_ERROR: HRESULT = 0xC000_00E5u32 as i32;
pub const ND_INVALID_PARAMETER_1: HRESULT = 0xC000_00EFu32 as i32;
pub const ND_INVALID_PARAMETER_2: HRESULT = 0xC000_00F0u32 as i32;
pub const ND_INVALID_PARAMETER_3: HRESULT = 0xC000_00F1u32 as i32;
pub const ND_INVALID_PARAMETER_4: HRESULT = 0xC000_00F2u32 as i32;
pub const ND_INVALID_PARAMETER_5: HRESULT = 0xC000_00F3u32 as i32;
pub const ND_INVALID_PARAMETER_6: HRESULT = 0xC000_00F4u32 as i32;
pub const ND_INVALID_PARAMETER_7: HRESULT = 0xC000_00F5u32 as i32;
pub const ND_INVALID_PARAMETER_8: HRESULT = 0xC000_00F6u32 as i32;
pub const ND_INVALID_PARAMETER_9: HRESULT = 0xC000_00F7u32 as i32;
pub const ND_INVALID_PARAMETER_10: HRESULT = 0xC000_00F8u32 as i32;
pub const ND_CANCELED: HRESULT = 0xC000_0120u32 as i32;
pub const ND_REMOTE_ERROR: HRESULT = 0xC000_013Du32 as i32;
pub const ND_INVALID_ADDRESS: HRESULT = 0xC000_0141u32 as i32;
pub const ND_INVALID_DEVICE_STATE: HRESULT = 0xC000_0184u32 as i32;
pub const ND_INVALID_BUFFER_SIZE: HRESULT = 0xC000_0206u32 as i32;
pub const ND_TOO_MANY_ADDRESSES: HRESULT = 0xC000_0209u32 as i32;
pub const ND_ADDRESS_ALREADY_EXISTS: HRESULT = 0xC000_020Au32 as i32;
pub const ND_CONNECTION_REFUSED: HRESULT = 0xC000_0236u32 as i32;
pub const ND_CONNECTION_INVALID: HRESULT = 0xC000_023Au32 as i32;
pub const ND_CONNECTION_ACTIVE: HRESULT = 0xC000_023Bu32 as i32;
pub const ND_NETWORK_UNREACHABLE: HRESULT = 0xC000_023Cu32 as i32;
pub const ND_HOST_UNREACHABLE: HRESULT = 0xC000_023Du32 as i32;
pub const ND_CONNECTION_ABORTED: HRESULT = 0xC000_0241u32 as i32;
pub const ND_DEVICE_REMOVED: HRESULT = 0xC000_02B6u32 as i32;

/// `SUCCEEDED` as the SDK defines it, severity bit only. `ND_TIMEOUT` and
/// `ND_PENDING` are success-severity values, so a completion wait must test
/// them explicitly rather than relying on this predicate alone.
#[inline]
pub const fn SUCCEEDED(hr: HRESULT) -> bool {
    hr >= 0
}

/// `FAILED` as the SDK defines it, severity bit only.
#[inline]
pub const fn FAILED(hr: HRESULT) -> bool {
    hr < 0
}

// ---------------------------------------------------------------------------
// ND2 data structures (nddef.h)
// ---------------------------------------------------------------------------

/// `ND2_ADAPTER_INFO`. A caller of `IND2Adapter::Query` sets `InfoVersion` to
/// `ND_VERSION_2` and `*pcbInfo` to `size_of::<ND2_ADAPTER_INFO>()` first.
#[repr(C)]
pub struct ND2_ADAPTER_INFO {
    pub InfoVersion: ULONG,
    pub VendorId: UINT16,
    pub DeviceId: UINT16,
    pub AdapterId: UINT64,
    pub MaxRegistrationSize: SIZE_T,
    pub MaxWindowSize: SIZE_T,
    pub MaxInitiatorSge: ULONG,
    pub MaxReceiveSge: ULONG,
    pub MaxReadSge: ULONG,
    pub MaxTransferLength: ULONG,
    pub MaxInlineDataSize: ULONG,
    pub MaxInboundReadLimit: ULONG,
    pub MaxOutboundReadLimit: ULONG,
    pub MaxReceiveQueueDepth: ULONG,
    pub MaxInitiatorQueueDepth: ULONG,
    pub MaxSharedReceiveQueueDepth: ULONG,
    pub MaxCompletionQueueDepth: ULONG,
    pub InlineRequestThreshold: ULONG,
    pub LargeRequestThreshold: ULONG,
    pub MaxCallerData: ULONG,
    pub MaxCalleeData: ULONG,
    pub AdapterFlags: ULONG,
}

// Drivers write this value into a completion. Any 32-bit value has a valid
// representation so the consumer can reject an unknown operation.
#[repr(transparent)]
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct ND2_REQUEST_TYPE(pub i32);
impl ND2_REQUEST_TYPE {
    pub const Nd2RequestTypeReceive: Self = Self(0);
    pub const Nd2RequestTypeSend: Self = Self(1);
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct ND2_RESULT {
    pub Status: HRESULT,
    pub BytesTransferred: ULONG,
    pub QueuePairContext: *mut c_void,
    pub RequestContext: *mut c_void,
    pub RequestType: ND2_REQUEST_TYPE,
}

#[repr(C)]
pub struct ND2_SGE {
    pub Buffer: *mut c_void,
    pub BufferLength: ULONG,
    pub MemoryRegionToken: UINT32,
}

// ---------------------------------------------------------------------------
// Winsock address structures (winsock2.h / ws2def.h)
// ---------------------------------------------------------------------------

pub const AF_INET: i32 = 2;
pub const AF_INET6: i32 = 23;
pub const WINSOCK_VERSION_2_2: USHORT = 0x0202;

#[repr(C)]
pub struct sockaddr {
    pub sa_family: ADDRESS_FAMILY,
    pub sa_data: [i8; 14],
}
pub type SOCKADDR = sockaddr;

/// The C type is a union; the 32-bit IPv4 address word is all an ND consumer
/// needs, and a one-word struct has identical size, alignment and bit layout.
#[repr(C)]
pub struct in_addr {
    pub S_addr: u32,
}
pub type IN_ADDR = in_addr;

#[repr(C)]
pub struct sockaddr_in {
    pub sin_family: ADDRESS_FAMILY,
    pub sin_port: USHORT,
    pub sin_addr: IN_ADDR,
    pub sin_zero: [i8; 8],
}
pub type SOCKADDR_IN = sockaddr_in;

/// The C type is a union of byte/word views; the 16 raw address bytes are the
/// ABI-visible content.
#[repr(C, align(2))]
pub struct in6_addr {
    pub s6_addr: [u8; 16],
}
pub type IN6_ADDR = in6_addr;

#[repr(C)]
pub struct sockaddr_in6 {
    pub sin6_family: ADDRESS_FAMILY,
    pub sin6_port: USHORT,
    pub sin6_flowinfo: ULONG,
    pub sin6_addr: IN6_ADDR,
    pub sin6_scope_id: ULONG,
}
pub type SOCKADDR_IN6 = sockaddr_in6;

#[repr(C)]
pub struct SOCKET_ADDRESS {
    pub lpSockaddr: *mut SOCKADDR,
    pub iSockaddrLength: INT,
}

/// `Address` is `SOCKET_ADDRESS[1]` in the header but is a variable-length
/// array in practice: allocate `8 + 16 * count` bytes and read `count`
/// elements starting at `Address`.
#[repr(C)]
pub struct SOCKET_ADDRESS_LIST {
    pub iAddressCount: INT,
    pub Address: [SOCKET_ADDRESS; 1],
}

#[repr(C)]
pub struct WSADATA {
    pub wVersion: USHORT,
    pub wHighVersion: USHORT,
    pub iMaxSockets: USHORT,
    pub iMaxUdpDg: USHORT,
    pub lpVendorInfo: *mut i8,
    pub szDescription: [i8; 257],
    pub szSystemStatus: [i8; 129],
}

// ---------------------------------------------------------------------------
// OVERLAPPED (winnt.h) and kernel32 constants
// ---------------------------------------------------------------------------

#[repr(C)]
#[derive(Clone, Copy)]
pub struct OVERLAPPED_OFFSET {
    pub Offset: DWORD,
    pub OffsetHigh: DWORD,
}

#[repr(C)]
pub union OVERLAPPED_OFFSET_UNION {
    pub Anonymous: OVERLAPPED_OFFSET,
    pub Pointer: LPVOID,
}

#[repr(C)]
pub struct OVERLAPPED {
    pub Internal: ULONG_PTR,
    pub InternalHigh: ULONG_PTR,
    pub Anonymous: OVERLAPPED_OFFSET_UNION,
    pub hEvent: HANDLE,
}

pub const MEM_COMMIT: DWORD = 0x0000_1000;
pub const MEM_RESERVE: DWORD = 0x0000_2000;
pub const MEM_RELEASE: DWORD = 0x0000_8000;
pub const PAGE_READWRITE: DWORD = 0x0000_0004;

pub const INFINITE: DWORD = 0xFFFF_FFFF;
pub const WAIT_OBJECT_0: DWORD = 0x0000_0000;
pub const WAIT_ABANDONED: DWORD = 0x0000_0080;
pub const WAIT_TIMEOUT: DWORD = 0x0000_0102;
pub const WAIT_FAILED: DWORD = 0xFFFF_FFFF;

pub const TRUE: BOOL = 1;
pub const FALSE: BOOL = 0;
pub const INVALID_HANDLE_VALUE: HANDLE = usize::MAX as HANDLE;

// ---------------------------------------------------------------------------
// COM slots in SDK order. Unused entries are opaque and may contain null pointers.
// ---------------------------------------------------------------------------

/// `IUnknown`: 3 slots.
#[repr(C)]
pub struct IUnknownVtbl {
    // 0
    pub QueryInterface: *const c_void,
    // 1
    pub AddRef: *const c_void,
    // 2
    pub Release: unsafe extern "system" fn(this: *mut c_void) -> ULONG,
}

/// `IND2Overlapped`: `IUnknown` (0-2) then `CancelOverlappedRequests` and
/// `GetOverlappedResult`.
#[repr(C)]
pub struct IND2OverlappedVtbl {
    // 0
    pub QueryInterface: *const c_void,
    // 1
    pub AddRef: *const c_void,
    // 2
    pub Release: unsafe extern "system" fn(this: *mut c_void) -> ULONG,
    // 3
    pub CancelOverlappedRequests: unsafe extern "system" fn(this: *mut c_void) -> HRESULT,
    // 4
    pub GetOverlappedResult: unsafe extern "system" fn(
        this: *mut c_void,
        pOverlapped: *mut OVERLAPPED,
        wait: BOOL,
    ) -> HRESULT,
}

/// `IND2Adapter`: `IUnknown` (0-2) then 11 adapter slots.
#[repr(C)]
pub struct IND2AdapterVtbl {
    // 0
    pub QueryInterface: *const c_void,
    // 1
    pub AddRef: *const c_void,
    // 2
    pub Release: unsafe extern "system" fn(this: *mut c_void) -> ULONG,
    // 3
    pub CreateOverlappedFile:
        unsafe extern "system" fn(this: *mut c_void, phOverlappedFile: *mut HANDLE) -> HRESULT,
    // 4
    pub Query: unsafe extern "system" fn(
        this: *mut c_void,
        pInfo: *mut ND2_ADAPTER_INFO,
        pcbInfo: *mut ULONG,
    ) -> HRESULT,
    // 5
    pub QueryAddressList: *const c_void,
    // 6
    pub CreateCompletionQueue: unsafe extern "system" fn(
        this: *mut c_void,
        iid: REFIID,
        hOverlappedFile: HANDLE,
        queueDepth: ULONG,
        group: USHORT,
        affinity: KAFFINITY,
        ppCompletionQueue: *mut LPVOID,
    ) -> HRESULT,
    // 7
    pub CreateMemoryRegion: unsafe extern "system" fn(
        this: *mut c_void,
        iid: REFIID,
        hOverlappedFile: HANDLE,
        ppMemoryRegion: *mut LPVOID,
    ) -> HRESULT,
    // 8
    pub CreateMemoryWindow: *const c_void,
    // 9
    pub CreateSharedReceiveQueue: *const c_void,
    // 10
    pub CreateQueuePair: unsafe extern "system" fn(
        this: *mut c_void,
        iid: REFIID,
        pReceiveCompletionQueue: *mut c_void,
        pInitiatorCompletionQueue: *mut c_void,
        context: *mut c_void,
        receiveQueueDepth: ULONG,
        initiatorQueueDepth: ULONG,
        maxReceiveRequestSge: ULONG,
        maxInitiatorRequestSge: ULONG,
        inlineDataSize: ULONG,
        ppQueuePair: *mut LPVOID,
    ) -> HRESULT,
    // 11
    pub CreateQueuePairWithSrq: *const c_void,
    // 12
    pub CreateConnector: unsafe extern "system" fn(
        this: *mut c_void,
        iid: REFIID,
        hOverlappedFile: HANDLE,
        ppConnector: *mut LPVOID,
    ) -> HRESULT,
    // 13
    pub CreateListener: unsafe extern "system" fn(
        this: *mut c_void,
        iid: REFIID,
        hOverlappedFile: HANDLE,
        ppListener: *mut LPVOID,
    ) -> HRESULT,
}

/// `IND2MemoryRegion`: `IND2Overlapped` (0-4) then the four MR slots.
#[repr(C)]
pub struct IND2MemoryRegionVtbl {
    // 0
    pub QueryInterface: *const c_void,
    // 1
    pub AddRef: *const c_void,
    // 2
    pub Release: unsafe extern "system" fn(this: *mut c_void) -> ULONG,
    // 3
    pub CancelOverlappedRequests: unsafe extern "system" fn(this: *mut c_void) -> HRESULT,
    // 4
    pub GetOverlappedResult: unsafe extern "system" fn(
        this: *mut c_void,
        pOverlapped: *mut OVERLAPPED,
        wait: BOOL,
    ) -> HRESULT,
    // 5
    pub Register: unsafe extern "system" fn(
        this: *mut c_void,
        pBuffer: *const c_void,
        cbBuffer: SIZE_T,
        flags: ULONG,
        pOverlapped: *mut OVERLAPPED,
    ) -> HRESULT,
    // 6
    pub Deregister:
        unsafe extern "system" fn(this: *mut c_void, pOverlapped: *mut OVERLAPPED) -> HRESULT,
    // 7
    pub GetLocalToken: unsafe extern "system" fn(this: *mut c_void) -> UINT32,
    // 8
    pub GetRemoteToken: *const c_void,
}

/// `IND2CompletionQueue`: `IND2Overlapped` (0-4) then the four CQ slots.
#[repr(C)]
pub struct IND2CompletionQueueVtbl {
    // 0
    pub QueryInterface: *const c_void,
    // 1
    pub AddRef: *const c_void,
    // 2
    pub Release: unsafe extern "system" fn(this: *mut c_void) -> ULONG,
    // 3
    pub CancelOverlappedRequests: unsafe extern "system" fn(this: *mut c_void) -> HRESULT,
    // 4
    pub GetOverlappedResult: unsafe extern "system" fn(
        this: *mut c_void,
        pOverlapped: *mut OVERLAPPED,
        wait: BOOL,
    ) -> HRESULT,
    // 5
    pub GetNotifyAffinity: *const c_void,
    // 6
    pub Resize: *const c_void,
    // 7
    pub Notify: *const c_void,
    // 8
    pub GetResults: unsafe extern "system" fn(
        this: *mut c_void,
        results: *mut ND2_RESULT,
        nResults: ULONG,
    ) -> ULONG,
}

/// `IND2QueuePair`: `IUnknown` (0-2) then the seven QP slots.
#[repr(C)]
pub struct IND2QueuePairVtbl {
    // 0
    pub QueryInterface: *const c_void,
    // 1
    pub AddRef: *const c_void,
    // 2
    pub Release: unsafe extern "system" fn(this: *mut c_void) -> ULONG,
    // 3
    pub Flush: unsafe extern "system" fn(this: *mut c_void) -> HRESULT,
    // 4
    pub Send: unsafe extern "system" fn(
        this: *mut c_void,
        requestContext: *mut c_void,
        sge: *const ND2_SGE,
        nSge: ULONG,
        flags: ULONG,
    ) -> HRESULT,
    // 5
    pub Receive: unsafe extern "system" fn(
        this: *mut c_void,
        requestContext: *mut c_void,
        sge: *const ND2_SGE,
        nSge: ULONG,
    ) -> HRESULT,
    // 6
    pub Bind: unsafe extern "system" fn(
        this: *mut c_void,
        requestContext: *mut c_void,
        pMemoryRegion: *mut c_void,
        pMemoryWindow: *mut c_void,
        pBuffer: *const c_void,
        cbBuffer: SIZE_T,
        flags: ULONG,
    ) -> HRESULT,
    // 7
    pub Invalidate: *const c_void,
    // 8
    pub Read: NdTransfer,
    // 9
    pub Write: NdTransfer,
}

/// Both one-sided IND2QueuePair methods take the remote VA and provider token.
pub type NdTransfer = unsafe extern "system" fn(
    this: *mut c_void,
    request_context: *mut c_void,
    sge: *const ND2_SGE,
    n_sge: ULONG,
    remote_address: UINT64,
    remote_token: UINT32,
    flags: ULONG,
) -> HRESULT;

/// `IND2Listener`: `IND2Overlapped` (0-4) then the four listener slots.
#[repr(C)]
pub struct IND2ListenerVtbl {
    // 0
    pub QueryInterface: *const c_void,
    // 1
    pub AddRef: *const c_void,
    // 2
    pub Release: unsafe extern "system" fn(this: *mut c_void) -> ULONG,
    // 3
    pub CancelOverlappedRequests: unsafe extern "system" fn(this: *mut c_void) -> HRESULT,
    // 4
    pub GetOverlappedResult: unsafe extern "system" fn(
        this: *mut c_void,
        pOverlapped: *mut OVERLAPPED,
        wait: BOOL,
    ) -> HRESULT,
    // 5
    pub Bind: unsafe extern "system" fn(
        this: *mut c_void,
        pAddress: *const SOCKADDR,
        cbAddress: ULONG,
    ) -> HRESULT,
    // 6
    pub Listen: unsafe extern "system" fn(this: *mut c_void, backlog: ULONG) -> HRESULT,
    // 7
    pub GetLocalAddress: *const c_void,
    // 8
    pub GetConnectionRequest: unsafe extern "system" fn(
        this: *mut c_void,
        pConnector: *mut c_void,
        pOverlapped: *mut OVERLAPPED,
    ) -> HRESULT,
}

/// `IND2Connector`: `IND2Overlapped` (0-4) then the eleven connector slots.
#[repr(C)]
pub struct IND2ConnectorVtbl {
    // 0
    pub QueryInterface: *const c_void,
    // 1
    pub AddRef: *const c_void,
    // 2
    pub Release: unsafe extern "system" fn(this: *mut c_void) -> ULONG,
    // 3
    pub CancelOverlappedRequests: unsafe extern "system" fn(this: *mut c_void) -> HRESULT,
    // 4
    pub GetOverlappedResult: unsafe extern "system" fn(
        this: *mut c_void,
        pOverlapped: *mut OVERLAPPED,
        wait: BOOL,
    ) -> HRESULT,
    // 5
    pub Bind: unsafe extern "system" fn(
        this: *mut c_void,
        pAddress: *const SOCKADDR,
        cbAddress: ULONG,
    ) -> HRESULT,
    // 6
    pub Connect: unsafe extern "system" fn(
        this: *mut c_void,
        pQueuePair: *mut c_void,
        pDestAddress: *const SOCKADDR,
        cbDestAddress: ULONG,
        inboundReadLimit: ULONG,
        outboundReadLimit: ULONG,
        pPrivateData: *const c_void,
        cbPrivateData: ULONG,
        pOverlapped: *mut OVERLAPPED,
    ) -> HRESULT,
    // 7
    pub CompleteConnect:
        unsafe extern "system" fn(this: *mut c_void, pOverlapped: *mut OVERLAPPED) -> HRESULT,
    // 8
    pub Accept: unsafe extern "system" fn(
        this: *mut c_void,
        pQueuePair: *mut c_void,
        inboundReadLimit: ULONG,
        outboundReadLimit: ULONG,
        pPrivateData: *const c_void,
        cbPrivateData: ULONG,
        pOverlapped: *mut OVERLAPPED,
    ) -> HRESULT,
    // 9
    pub Reject: *const c_void,
    // 10
    pub GetReadLimits: *const c_void,
    // 11
    pub GetPrivateData: *const c_void,
    // 12
    pub GetLocalAddress: *const c_void,
    // 13
    pub GetPeerAddress: *const c_void,
    // 14
    pub NotifyDisconnect:
        unsafe extern "system" fn(this: *mut c_void, pOverlapped: *mut OVERLAPPED) -> HRESULT,
    // 15
    pub Disconnect:
        unsafe extern "system" fn(this: *mut c_void, pOverlapped: *mut OVERLAPPED) -> HRESULT,
}

// ---------------------------------------------------------------------------
// Interface object layouts: one vtable pointer at offset zero
// ---------------------------------------------------------------------------

#[repr(C)]
pub struct IUnknown {
    pub lpVtbl: *const IUnknownVtbl,
}

#[repr(C)]
pub struct IND2Overlapped {
    pub lpVtbl: *const IND2OverlappedVtbl,
}

#[repr(C)]
pub struct IND2Adapter {
    pub lpVtbl: *const IND2AdapterVtbl,
}

#[repr(C)]
pub struct IND2MemoryRegion {
    pub lpVtbl: *const IND2MemoryRegionVtbl,
}

#[repr(C)]
pub struct IND2CompletionQueue {
    pub lpVtbl: *const IND2CompletionQueueVtbl,
}

#[repr(C)]
pub struct IND2QueuePair {
    pub lpVtbl: *const IND2QueuePairVtbl,
}

#[repr(C)]
pub struct IND2Listener {
    pub lpVtbl: *const IND2ListenerVtbl,
}

#[repr(C)]
pub struct IND2Connector {
    pub lpVtbl: *const IND2ConnectorVtbl,
}

// ---------------------------------------------------------------------------
// NetworkDirect helper API (ndutil.lib, ndsupport.h)
// ---------------------------------------------------------------------------

extern "system" {
    pub fn NdStartup() -> HRESULT;
    pub fn NdCleanup() -> HRESULT;
    pub fn NdQueryAddressList(
        flags: DWORD,
        pAddressList: *mut SOCKET_ADDRESS_LIST,
        pcbAddressList: *mut SIZE_T,
    ) -> HRESULT;
    pub fn NdOpenAdapter(
        iid: REFIID,
        pAddress: *const SOCKADDR,
        cbAddress: SIZE_T,
        ppIAdapter: *mut LPVOID,
    ) -> HRESULT;
}

// ---------------------------------------------------------------------------
// kernel32: memory, events and timing used by a bench/probe
// ---------------------------------------------------------------------------

#[link(name = "kernel32")]
extern "system" {
    pub fn VirtualAlloc(
        lpAddress: LPVOID,
        dwSize: SIZE_T,
        flAllocationType: DWORD,
        flProtect: DWORD,
    ) -> LPVOID;
    pub fn VirtualFree(lpAddress: LPVOID, dwSize: SIZE_T, dwFreeType: DWORD) -> BOOL;
    pub fn CreateEventW(
        lpEventAttributes: *const c_void,
        bManualReset: BOOL,
        bInitialState: BOOL,
        lpName: *const u16,
    ) -> HANDLE;
    pub fn SetEvent(hEvent: HANDLE) -> BOOL;
    pub fn ResetEvent(hEvent: HANDLE) -> BOOL;
    pub fn WaitForSingleObject(hHandle: HANDLE, dwMilliseconds: DWORD) -> DWORD;
    pub fn CloseHandle(hObject: HANDLE) -> BOOL;
    pub fn GetLastError() -> DWORD;
    pub fn GetTickCount64() -> u64;
    pub fn SwitchToThread() -> BOOL;
    pub fn Sleep(dwMilliseconds: DWORD);
    pub fn QueryPerformanceCounter(lpPerformanceCount: *mut i64) -> BOOL;
    pub fn QueryPerformanceFrequency(lpPerformanceFrequency: *mut i64) -> BOOL;
}

// ---------------------------------------------------------------------------
// Winsock startup and byte-order helpers
// ---------------------------------------------------------------------------

#[link(name = "ws2_32")]
extern "system" {
    pub fn WSAStartup(wVersionRequested: USHORT, lpWSAData: *mut WSADATA) -> i32;
    pub fn WSACleanup() -> i32;
    pub fn WSAGetLastError() -> i32;
    pub fn htons(hostshort: USHORT) -> USHORT;
    pub fn ntohs(netshort: USHORT) -> USHORT;
}

// ---------------------------------------------------------------------------
// x64 layout checks
// ---------------------------------------------------------------------------

const _: () = {
    assert!(core::mem::size_of::<usize>() == 8);
    assert!(core::mem::size_of::<GUID>() == 16);
    assert!(core::mem::offset_of!(GUID, Data2) == 4);
    assert!(core::mem::offset_of!(GUID, Data3) == 6);
    assert!(core::mem::offset_of!(GUID, Data4) == 8);
};

const _: () = {
    assert!(core::mem::size_of::<ND2_ADAPTER_INFO>() == 96);
    assert!(core::mem::offset_of!(ND2_ADAPTER_INFO, InfoVersion) == 0);
    assert!(core::mem::offset_of!(ND2_ADAPTER_INFO, VendorId) == 4);
    assert!(core::mem::offset_of!(ND2_ADAPTER_INFO, DeviceId) == 6);
    assert!(core::mem::offset_of!(ND2_ADAPTER_INFO, AdapterId) == 8);
    assert!(core::mem::offset_of!(ND2_ADAPTER_INFO, MaxRegistrationSize) == 16);
    assert!(core::mem::offset_of!(ND2_ADAPTER_INFO, MaxWindowSize) == 24);
    assert!(core::mem::offset_of!(ND2_ADAPTER_INFO, MaxInitiatorSge) == 32);
    assert!(core::mem::offset_of!(ND2_ADAPTER_INFO, MaxTransferLength) == 44);
    assert!(core::mem::offset_of!(ND2_ADAPTER_INFO, MaxInlineDataSize) == 48);
    assert!(core::mem::offset_of!(ND2_ADAPTER_INFO, MaxCompletionQueueDepth) == 72);
    assert!(core::mem::offset_of!(ND2_ADAPTER_INFO, AdapterFlags) == 92);
};

const _: () = {
    assert!(core::mem::size_of::<ND2_RESULT>() == 32);
    assert!(core::mem::offset_of!(ND2_RESULT, Status) == 0);
    assert!(core::mem::offset_of!(ND2_RESULT, BytesTransferred) == 4);
    assert!(core::mem::offset_of!(ND2_RESULT, QueuePairContext) == 8);
    assert!(core::mem::offset_of!(ND2_RESULT, RequestContext) == 16);
    assert!(core::mem::offset_of!(ND2_RESULT, RequestType) == 24);

    assert!(core::mem::size_of::<ND2_SGE>() == 16);
    assert!(core::mem::offset_of!(ND2_SGE, Buffer) == 0);
    assert!(core::mem::offset_of!(ND2_SGE, BufferLength) == 8);
    assert!(core::mem::offset_of!(ND2_SGE, MemoryRegionToken) == 12);
};

const _: () = {
    assert!(core::mem::size_of::<sockaddr>() == 16);
    assert!(core::mem::offset_of!(sockaddr, sa_family) == 0);
    assert!(core::mem::offset_of!(sockaddr, sa_data) == 2);

    assert!(core::mem::size_of::<in_addr>() == 4);
    assert!(core::mem::size_of::<sockaddr_in>() == 16);
    assert!(core::mem::offset_of!(sockaddr_in, sin_family) == 0);
    assert!(core::mem::offset_of!(sockaddr_in, sin_port) == 2);
    assert!(core::mem::offset_of!(sockaddr_in, sin_addr) == 4);
    assert!(core::mem::offset_of!(sockaddr_in, sin_zero) == 8);

    assert!(core::mem::size_of::<in6_addr>() == 16);
    assert!(core::mem::size_of::<sockaddr_in6>() == 28);
    assert!(core::mem::offset_of!(sockaddr_in6, sin6_family) == 0);
    assert!(core::mem::offset_of!(sockaddr_in6, sin6_port) == 2);
    assert!(core::mem::offset_of!(sockaddr_in6, sin6_flowinfo) == 4);
    assert!(core::mem::offset_of!(sockaddr_in6, sin6_addr) == 8);
    assert!(core::mem::offset_of!(sockaddr_in6, sin6_scope_id) == 24);

    assert!(core::mem::size_of::<SOCKET_ADDRESS>() == 16);
    assert!(core::mem::offset_of!(SOCKET_ADDRESS, lpSockaddr) == 0);
    assert!(core::mem::offset_of!(SOCKET_ADDRESS, iSockaddrLength) == 8);

    assert!(core::mem::size_of::<SOCKET_ADDRESS_LIST>() == 24);
    assert!(core::mem::offset_of!(SOCKET_ADDRESS_LIST, iAddressCount) == 0);
    assert!(core::mem::offset_of!(SOCKET_ADDRESS_LIST, Address) == 8);

    assert!(core::mem::size_of::<WSADATA>() == 408);
    assert!(core::mem::offset_of!(WSADATA, wVersion) == 0);
    assert!(core::mem::offset_of!(WSADATA, wHighVersion) == 2);
    assert!(core::mem::offset_of!(WSADATA, iMaxSockets) == 4);
    assert!(core::mem::offset_of!(WSADATA, iMaxUdpDg) == 6);
    assert!(core::mem::offset_of!(WSADATA, lpVendorInfo) == 8);
    assert!(core::mem::offset_of!(WSADATA, szDescription) == 16);
    assert!(core::mem::offset_of!(WSADATA, szSystemStatus) == 273);
};

const _: () = {
    assert!(core::mem::size_of::<OVERLAPPED>() == 32);
    assert!(core::mem::offset_of!(OVERLAPPED, Internal) == 0);
    assert!(core::mem::offset_of!(OVERLAPPED, InternalHigh) == 8);
    assert!(core::mem::offset_of!(OVERLAPPED, Anonymous) == 16);
    assert!(core::mem::offset_of!(OVERLAPPED, hEvent) == 24);
};

const _: () = {
    assert!(core::mem::size_of::<IUnknown>() == 8);
    assert!(core::mem::size_of::<IND2Overlapped>() == 8);
    assert!(core::mem::size_of::<IND2Adapter>() == 8);
    assert!(core::mem::size_of::<IND2MemoryRegion>() == 8);
    assert!(core::mem::size_of::<IND2CompletionQueue>() == 8);
    assert!(core::mem::size_of::<IND2QueuePair>() == 8);
    assert!(core::mem::size_of::<IND2Listener>() == 8);
    assert!(core::mem::size_of::<IND2Connector>() == 8);

    assert!(core::mem::offset_of!(IUnknown, lpVtbl) == 0);
    assert!(core::mem::offset_of!(IND2Overlapped, lpVtbl) == 0);
    assert!(core::mem::offset_of!(IND2Adapter, lpVtbl) == 0);
    assert!(core::mem::offset_of!(IND2MemoryRegion, lpVtbl) == 0);
    assert!(core::mem::offset_of!(IND2CompletionQueue, lpVtbl) == 0);
    assert!(core::mem::offset_of!(IND2QueuePair, lpVtbl) == 0);
    assert!(core::mem::offset_of!(IND2Listener, lpVtbl) == 0);
    assert!(core::mem::offset_of!(IND2Connector, lpVtbl) == 0);
};

const _: () = {
    assert!(core::mem::size_of::<IUnknownVtbl>() == 3 * 8);

    assert!(core::mem::size_of::<IND2OverlappedVtbl>() == 5 * 8);
    assert!(core::mem::offset_of!(IND2OverlappedVtbl, CancelOverlappedRequests) == 3 * 8);
    assert!(core::mem::offset_of!(IND2OverlappedVtbl, GetOverlappedResult) == 4 * 8);

    assert!(core::mem::size_of::<IND2AdapterVtbl>() == 14 * 8);
    assert!(core::mem::offset_of!(IND2AdapterVtbl, CreateOverlappedFile) == 3 * 8);
    assert!(core::mem::offset_of!(IND2AdapterVtbl, Query) == 4 * 8);
    assert!(core::mem::offset_of!(IND2AdapterVtbl, QueryAddressList) == 5 * 8);
    assert!(core::mem::offset_of!(IND2AdapterVtbl, CreateCompletionQueue) == 6 * 8);
    assert!(core::mem::offset_of!(IND2AdapterVtbl, CreateMemoryRegion) == 7 * 8);
    assert!(core::mem::offset_of!(IND2AdapterVtbl, CreateMemoryWindow) == 8 * 8);
    assert!(core::mem::offset_of!(IND2AdapterVtbl, CreateSharedReceiveQueue) == 9 * 8);
    assert!(core::mem::offset_of!(IND2AdapterVtbl, CreateQueuePair) == 10 * 8);
    assert!(core::mem::offset_of!(IND2AdapterVtbl, CreateQueuePairWithSrq) == 11 * 8);
    assert!(core::mem::offset_of!(IND2AdapterVtbl, CreateConnector) == 12 * 8);
    assert!(core::mem::offset_of!(IND2AdapterVtbl, CreateListener) == 13 * 8);

    assert!(core::mem::size_of::<IND2MemoryRegionVtbl>() == 9 * 8);
    assert!(core::mem::offset_of!(IND2MemoryRegionVtbl, Register) == 5 * 8);
    assert!(core::mem::offset_of!(IND2MemoryRegionVtbl, Deregister) == 6 * 8);
    assert!(core::mem::offset_of!(IND2MemoryRegionVtbl, GetLocalToken) == 7 * 8);
    assert!(core::mem::offset_of!(IND2MemoryRegionVtbl, GetRemoteToken) == 8 * 8);

    assert!(core::mem::size_of::<IND2CompletionQueueVtbl>() == 9 * 8);
    assert!(core::mem::offset_of!(IND2CompletionQueueVtbl, GetNotifyAffinity) == 5 * 8);
    assert!(core::mem::offset_of!(IND2CompletionQueueVtbl, Resize) == 6 * 8);
    assert!(core::mem::offset_of!(IND2CompletionQueueVtbl, Notify) == 7 * 8);
    assert!(core::mem::offset_of!(IND2CompletionQueueVtbl, GetResults) == 8 * 8);

    assert!(core::mem::size_of::<IND2QueuePairVtbl>() == 10 * 8);
    assert!(core::mem::offset_of!(IND2QueuePairVtbl, Flush) == 3 * 8);
    assert!(core::mem::offset_of!(IND2QueuePairVtbl, Send) == 4 * 8);
    assert!(core::mem::offset_of!(IND2QueuePairVtbl, Receive) == 5 * 8);
    assert!(core::mem::offset_of!(IND2QueuePairVtbl, Bind) == 6 * 8);
    assert!(core::mem::offset_of!(IND2QueuePairVtbl, Invalidate) == 7 * 8);
    assert!(core::mem::offset_of!(IND2QueuePairVtbl, Read) == 8 * 8);
    assert!(core::mem::offset_of!(IND2QueuePairVtbl, Write) == 9 * 8);

    assert!(core::mem::size_of::<IND2ListenerVtbl>() == 9 * 8);
    assert!(core::mem::offset_of!(IND2ListenerVtbl, Bind) == 5 * 8);
    assert!(core::mem::offset_of!(IND2ListenerVtbl, Listen) == 6 * 8);
    assert!(core::mem::offset_of!(IND2ListenerVtbl, GetLocalAddress) == 7 * 8);
    assert!(core::mem::offset_of!(IND2ListenerVtbl, GetConnectionRequest) == 8 * 8);

    assert!(core::mem::size_of::<IND2ConnectorVtbl>() == 16 * 8);
    assert!(core::mem::offset_of!(IND2ConnectorVtbl, Bind) == 5 * 8);
    assert!(core::mem::offset_of!(IND2ConnectorVtbl, Connect) == 6 * 8);
    assert!(core::mem::offset_of!(IND2ConnectorVtbl, CompleteConnect) == 7 * 8);
    assert!(core::mem::offset_of!(IND2ConnectorVtbl, Accept) == 8 * 8);
    assert!(core::mem::offset_of!(IND2ConnectorVtbl, Reject) == 9 * 8);
    assert!(core::mem::offset_of!(IND2ConnectorVtbl, GetReadLimits) == 10 * 8);
    assert!(core::mem::offset_of!(IND2ConnectorVtbl, GetPrivateData) == 11 * 8);
    assert!(core::mem::offset_of!(IND2ConnectorVtbl, GetLocalAddress) == 12 * 8);
    assert!(core::mem::offset_of!(IND2ConnectorVtbl, GetPeerAddress) == 13 * 8);
    assert!(core::mem::offset_of!(IND2ConnectorVtbl, NotifyDisconnect) == 14 * 8);
    assert!(core::mem::offset_of!(IND2ConnectorVtbl, Disconnect) == 15 * 8);
};
