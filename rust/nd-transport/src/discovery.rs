// SPDX-License-Identifier: Apache-2.0

//! NDv2 runtime ownership and adapter address inventory.
//!
//! This module is the RAII layer over the raw [`crate::ffi`] surface. A
//! [`Runtime`] owns the process-wide NetworkDirect and Winsock startup, an
//! [`Adapter`] owns exactly one `IND2Adapter` reference returned by
//! `NdOpenAdapter`, and [`Adapter::info`] reads the adapter limits through the
//! vtable without taking ownership. Nothing here is serialized; callers get
//! plain `std::net::SocketAddr` values or a borrowed `ND2_ADAPTER_INFO` value.
//!
//! Teardown order is fixed. An [`Adapter`] borrows its [`Runtime`], so the
//! adapter's `Release` always runs before the runtime can be dropped, and the
//! runtime drops `NdCleanup` before `WSACleanup`, mirroring startup.
//!
//! Address conversion is numeric only: no name resolution, no host-order
//! reinterpretation of the on-the-wire fields. Ports and IPv4 octets are
//! network order; the IPv6 flow and scope fields are forwarded exactly as
//! Winsock stores them, which is what `std`'s Windows conversion does too.

use std::marker::PhantomData;
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr, SocketAddrV4, SocketAddrV6};
use std::ptr;

use crate::ffi;

/// Maximum number of `NdQueryAddressList` buffer queries after the sizing
/// probe. A provider whose required size keeps growing is reported rather than
/// retried forever.
const MAX_QUERY_ATTEMPTS: usize = 4;

/// Hard ceiling on a provider-supplied address-list buffer. An NDv2 adapter
/// inventory is small; anything above this is a malformed provider response.
const MAX_ADDRESS_LIST_BYTES: usize = 4 * 1024 * 1024;

/// Granularity used to round `VirtualAlloc` reservations.
const VIRTUAL_ALLOC_GRANULARITY: usize = 4096;

// ---------------------------------------------------------------------------
// Runtime
// ---------------------------------------------------------------------------

/// Process-wide NDv2 and Winsock startup, owned for the lifetime of every
/// adapter opened through it.
pub struct Runtime {
    _wsa: ffi::WSADATA,
}

impl Runtime {
    /// Performs `WSAStartup(2.2)` followed by `NdStartup`, undoing the Winsock
    /// startup if NetworkDirect cannot be initialised.
    pub fn new() -> Result<Self, String> {
        let mut wsa: ffi::WSADATA = unsafe { core::mem::zeroed() };
        let rc = unsafe { ffi::WSAStartup(ffi::WINSOCK_VERSION_2_2, &mut wsa) };
        if rc != 0 {
            return Err(format!("WSAStartup(2.2) failed with Winsock error {rc}"));
        }
        if wsa.wVersion != ffi::WINSOCK_VERSION_2_2 {
            unsafe {
                let _ = ffi::WSACleanup();
            }
            return Err(format!(
                "Winsock 2.2 unavailable: WSAStartup negotiated version 0x{:04X}",
                wsa.wVersion
            ));
        }

        let hr = unsafe { ffi::NdStartup() };
        if hr != ffi::ND_SUCCESS {
            unsafe {
                let _ = ffi::WSACleanup();
            }
            return Err(format!("NdStartup failed: 0x{hr:08X}"));
        }

        Ok(Self { _wsa: wsa })
    }

    /// Returns the local RDMA addresses advertised by NDv2 providers only.
    ///
    /// The inventory is read with `ND_QUERY_EXCLUDE_NDv1_ADDRESSES` and is
    /// returned in provider order. An empty inventory is success, not an
    /// error, and carries no diagnostics.
    pub fn addresses(&self) -> Result<Vec<SocketAddr>, String> {
        // First pass, canonical ND helper convention: a null buffer and a zero
        // length return the required size (ND_BUFFER_OVERFLOW) or indicate an
        // empty inventory (ND_SUCCESS with nothing to copy).
        let mut probed: ffi::SIZE_T = 0;
        let probe = unsafe {
            ffi::NdQueryAddressList(
                ffi::ND_QUERY_EXCLUDE_NDv1_ADDRESSES,
                ptr::null_mut(),
                &mut probed,
            )
        };

        let min_list_bytes = core::mem::size_of::<ffi::SOCKET_ADDRESS_LIST>();
        let mut cb: usize = if probe == ffi::ND_SUCCESS {
            if probed == 0 {
                return Ok(Vec::new());
            }
            probed as usize
        } else if probe == ffi::ND_BUFFER_OVERFLOW {
            if probed == 0 {
                return Err(
                    "NdQueryAddressList reported ND_BUFFER_OVERFLOW but required zero bytes"
                        .to_owned(),
                );
            }
            probed as usize
        } else {
            return Err(format!(
                "NdQueryAddressList(size probe) failed: 0x{probe:08X}"
            ));
        };
        if cb < min_list_bytes {
            cb = min_list_bytes;
        }

        for attempt in 1..=MAX_QUERY_ATTEMPTS {
            if cb > MAX_ADDRESS_LIST_BYTES {
                return Err(format!(
                    "NdQueryAddressList requires {cb} bytes, above the {MAX_ADDRESS_LIST_BYTES} byte address list ceiling"
                ));
            }

            let buffer = AlignedBuffer::new(cb)?;
            let mut written: ffi::SIZE_T = cb as ffi::SIZE_T;
            let hr = unsafe {
                ffi::NdQueryAddressList(
                    ffi::ND_QUERY_EXCLUDE_NDv1_ADDRESSES,
                    buffer.base() as *mut ffi::SOCKET_ADDRESS_LIST,
                    &mut written,
                )
            };

            if hr == ffi::ND_SUCCESS {
                if written == 0 {
                    // Provider reports an empty inventory. Success, no data.
                    return Ok(Vec::new());
                }
                let len = written as usize;
                if len > buffer.len() {
                    return Err(format!(
                        "NdQueryAddressList reported writing {len} bytes into a {} byte buffer",
                        buffer.len()
                    ));
                }

                let count = unsafe { read_address_count(buffer.base(), len) }?;
                if count == 0 {
                    return Ok(Vec::new());
                }

                let table = address_table_bytes(count)?;
                if table > len {
                    // Success severity but the declared entries do not fit the
                    // bytes the provider says it wrote; grow once, bounded.
                    if attempt == MAX_QUERY_ATTEMPTS || table <= cb {
                        return Err(format!(
                            "NdQueryAddressList returned {count} addresses in only {len} bytes of a {cb} byte buffer"
                        ));
                    }
                    cb = table;
                    continue;
                }

                return unsafe { parse_address_list(buffer.base(), len, count) };
            }

            if hr == ffi::ND_BUFFER_OVERFLOW {
                let required = written as usize;
                if required <= cb {
                    return Err(format!(
                        "NdQueryAddressList reported ND_BUFFER_OVERFLOW for a {cb} byte buffer without increasing the {required} byte requirement"
                    ));
                }
                if attempt == MAX_QUERY_ATTEMPTS {
                    return Err(format!(
                        "NdQueryAddressList still required {required} bytes after {attempt} attempts"
                    ));
                }
                cb = required;
                continue;
            }

            return Err(format!("NdQueryAddressList failed: 0x{hr:08X}"));
        }

        Err(format!(
            "NdQueryAddressList did not settle within {MAX_QUERY_ATTEMPTS} attempts"
        ))
    }

    /// Opens the NDv2 adapter bound to `address`.
    ///
    /// The returned [`Adapter`] owns one interface reference and borrows this
    /// runtime, which keeps the adapter's `Release` ahead of runtime teardown.
    pub fn open(&self, address: SocketAddr) -> Result<Adapter<'_>, String> {
        let destination = SockaddrBuf::new(address);
        let mut raw: ffi::LPVOID = ptr::null_mut();
        let hr = unsafe {
            ffi::NdOpenAdapter(
                &ffi::IID_IND2Adapter,
                destination.as_sockaddr(),
                destination.len(),
                &mut raw,
            )
        };
        if hr != ffi::ND_SUCCESS {
            return Err(format!("NdOpenAdapter({address}) failed: 0x{hr:08X}"));
        }
        if raw.is_null() {
            return Err(format!(
                "NdOpenAdapter({address}) succeeded but returned a null IND2Adapter"
            ));
        }

        Ok(Adapter {
            raw: raw as *mut ffi::IND2Adapter,
            address,
            _runtime: PhantomData,
        })
    }
}

impl Drop for Runtime {
    fn drop(&mut self) {
        unsafe {
            let _ = ffi::NdCleanup();
            let _ = ffi::WSACleanup();
        }
    }
}

// ---------------------------------------------------------------------------
// Adapter
// ---------------------------------------------------------------------------

/// One owned `IND2Adapter` interface reference.
pub struct Adapter<'a> {
    raw: *mut ffi::IND2Adapter,
    address: SocketAddr,
    _runtime: PhantomData<&'a Runtime>,
}

impl Adapter<'_> {
    /// The borrowed raw interface pointer, valid until this adapter is
    /// dropped. Borrowed C ABI entry points may pass it to [`query_raw`].
    pub fn raw(&self) -> *mut ffi::IND2Adapter {
        self.raw
    }

    /// Queries the adapter limits, embedding the numeric open address in any
    /// diagnostic.
    pub fn info(&self) -> Result<ffi::ND2_ADAPTER_INFO, String> {
        unsafe { query_raw(self.raw) }.map_err(|err| format!("adapter {}: {err}", self.address))
    }
}

impl Drop for Adapter<'_> {
    fn drop(&mut self) {
        let adapter = self.raw;
        self.raw = ptr::null_mut();
        if adapter.is_null() {
            return;
        }
        unsafe {
            let vtbl = (*adapter).lpVtbl;
            if !vtbl.is_null() {
                let _ = ((*vtbl).Release)(adapter as *mut ffi::c_void);
            }
        }
    }
}

use crate::query_raw;

// ---------------------------------------------------------------------------
// Winsock address encoding
// ---------------------------------------------------------------------------

/// Encodes an IPv4 destination in the layout the ND helpers expect: the port
/// is stored big-endian (network order) and `S_addr` keeps the four address
/// octets in network order regardless of host endianness.
pub(crate) fn ipv4_sockaddr(address: SocketAddrV4) -> ffi::sockaddr_in {
    ffi::sockaddr_in {
        sin_family: ffi::AF_INET as ffi::ADDRESS_FAMILY,
        sin_port: address.port().to_be(),
        sin_addr: ffi::in_addr {
            S_addr: u32::from_ne_bytes(address.ip().octets()),
        },
        sin_zero: [0; 8],
    }
}

/// Stack storage large enough for either sockaddr shape, plus the byte length
/// `NdOpenAdapter` must receive for it.
struct SockaddrBuf {
    storage: ffi::sockaddr_in6,
    len_bytes: ffi::SIZE_T,
}

impl SockaddrBuf {
    fn new(address: SocketAddr) -> Self {
        let mut buffer = Self {
            storage: ffi::sockaddr_in6 {
                sin6_family: 0,
                sin6_port: 0,
                sin6_flowinfo: 0,
                sin6_addr: ffi::in6_addr { s6_addr: [0u8; 16] },
                sin6_scope_id: 0,
            },
            len_bytes: core::mem::size_of::<ffi::sockaddr_in6>() as ffi::SIZE_T,
        };

        match address {
            SocketAddr::V4(v4) => {
                let encoded = ipv4_sockaddr(v4);
                unsafe {
                    ptr::copy_nonoverlapping(
                        &encoded as *const ffi::sockaddr_in as *const u8,
                        &mut buffer.storage as *mut ffi::sockaddr_in6 as *mut u8,
                        core::mem::size_of::<ffi::sockaddr_in>(),
                    );
                }
                buffer.len_bytes = core::mem::size_of::<ffi::sockaddr_in>() as ffi::SIZE_T;
            }
            SocketAddr::V6(v6) => {
                buffer.storage = ffi::sockaddr_in6 {
                    sin6_family: ffi::AF_INET6 as ffi::ADDRESS_FAMILY,
                    sin6_port: v6.port().to_be(),
                    // Winsock keeps flowinfo and scope id in host order; std's
                    // Windows conversion forwards them unchanged.
                    sin6_flowinfo: v6.flowinfo(),
                    sin6_addr: ffi::in6_addr {
                        s6_addr: v6.ip().octets(),
                    },
                    sin6_scope_id: v6.scope_id(),
                };
                buffer.len_bytes = core::mem::size_of::<ffi::sockaddr_in6>() as ffi::SIZE_T;
            }
        }

        buffer
    }

    fn as_sockaddr(&self) -> *const ffi::SOCKADDR {
        &self.storage as *const ffi::sockaddr_in6 as *const ffi::SOCKADDR
    }

    fn len(&self) -> ffi::SIZE_T {
        self.len_bytes
    }
}

// ---------------------------------------------------------------------------
// Aligned address-list allocation
// ---------------------------------------------------------------------------

/// One page-granularity `VirtualAlloc` reservation holding a provider-filled
/// address list. The requested length is tracked so every `lpSockaddr` is
/// range-checked against the memory the provider was allowed to write.
struct AlignedBuffer {
    base: *mut u8,
    len: usize,
}

impl AlignedBuffer {
    fn new(len: usize) -> Result<Self, String> {
        if len == 0 {
            return Err("cannot allocate a zero length NDv2 address list buffer".to_owned());
        }
        let reserve = len
            .checked_add(VIRTUAL_ALLOC_GRANULARITY - 1)
            .map(|bytes| bytes & !(VIRTUAL_ALLOC_GRANULARITY - 1))
            .ok_or_else(|| format!("NDv2 address list size {len} overflows the allocation size"))?;

        let base = unsafe {
            ffi::VirtualAlloc(
                ptr::null_mut(),
                reserve,
                ffi::MEM_COMMIT | ffi::MEM_RESERVE,
                ffi::PAGE_READWRITE,
            )
        };
        if base.is_null() {
            let error = unsafe { ffi::GetLastError() };
            return Err(format!(
                "VirtualAlloc({reserve}) for the NDv2 address list failed with Win32 error {error}"
            ));
        }

        Ok(Self {
            base: base as *mut u8,
            len,
        })
    }

    fn base(&self) -> *mut u8 {
        self.base
    }

    fn len(&self) -> usize {
        self.len
    }
}

impl Drop for AlignedBuffer {
    fn drop(&mut self) {
        if self.base.is_null() {
            return;
        }
        unsafe {
            let _ = ffi::VirtualFree(self.base as ffi::LPVOID, 0, ffi::MEM_RELEASE);
        }
        self.base = ptr::null_mut();
    }
}

// ---------------------------------------------------------------------------
// Address-list parsing
// ---------------------------------------------------------------------------

/// Byte size of the fixed `SOCKET_ADDRESS` entry table for `count` entries,
/// with overflow checked.
fn address_table_bytes(count: usize) -> Result<usize, String> {
    let entry_size = core::mem::size_of::<ffi::SOCKET_ADDRESS>();
    let entries = count.checked_mul(entry_size).ok_or_else(|| {
        format!("address count {count} overflows the {entry_size} byte entry size")
    })?;
    let entries_off = core::mem::offset_of!(ffi::SOCKET_ADDRESS_LIST, Address);
    entries_off
        .checked_add(entries)
        .ok_or_else(|| format!("address count {count} overflows the address list table size"))
}

/// Reads `SOCKET_ADDRESS_LIST::iAddressCount` from a provider-filled buffer.
///
/// # Safety
/// `base` must point to `len` readable initialised bytes.
unsafe fn read_address_count(base: *const u8, len: usize) -> Result<usize, String> {
    if base.is_null() {
        return Err("address list buffer pointer is null".to_owned());
    }
    let field = core::mem::offset_of!(ffi::SOCKET_ADDRESS_LIST, iAddressCount);
    let need = field
        .checked_add(core::mem::size_of::<ffi::INT>())
        .ok_or_else(|| "address count offset overflows".to_owned())?;
    if len < need {
        return Err(format!(
            "address list of {len} bytes is too small to hold the {need} byte address count"
        ));
    }
    let raw = unsafe { ptr::read_unaligned(base.add(field) as *const ffi::INT) };
    if raw < 0 {
        return Err(format!(
            "address list reports a negative address count {raw}"
        ));
    }
    Ok(raw as usize)
}

/// Parses a provider-filled `SOCKET_ADDRESS_LIST` into numeric socket
/// addresses.
///
/// All offsets and sizes are computed with checked arithmetic. Every entry's
/// `lpSockaddr` must name a range that lies entirely inside `[base, base +
/// len)`, the aligned allocation the provider was given; anything else is a
/// deterministic error rather than a dereference. Ports and IPv4 octets are
/// converted from network order, and IPv6 scope/flow identifiers are preserved
/// exactly as Winsock stores them.
///
/// # Safety
/// `base` must be the start of a single live readable allocation of at least
/// `len` bytes, and `count` must be the `iAddressCount` value stored in that
/// buffer.
unsafe fn parse_address_list(
    base: *const u8,
    len: usize,
    count: usize,
) -> Result<Vec<SocketAddr>, String> {
    if base.is_null() {
        return Err("address list base pointer is null".to_owned());
    }
    if len > MAX_ADDRESS_LIST_BYTES {
        return Err(format!(
            "address list buffer of {len} bytes exceeds the {MAX_ADDRESS_LIST_BYTES} byte ceiling"
        ));
    }
    if count == 0 {
        return Ok(Vec::new());
    }

    let base_addr = base as usize;
    base_addr
        .checked_add(len)
        .ok_or_else(|| format!("address list range of {len} bytes overflows the address space"))?;

    let entries_off = core::mem::offset_of!(ffi::SOCKET_ADDRESS_LIST, Address);
    let entry_size = core::mem::size_of::<ffi::SOCKET_ADDRESS>();
    let family_size = core::mem::size_of::<ffi::ADDRESS_FAMILY>();

    let table_bytes = address_table_bytes(count)?;
    if table_bytes > len {
        return Err(format!(
            "address list truncated: {count} entries need {table_bytes} bytes of entry table, the buffer has {len}"
        ));
    }

    let mut addresses = Vec::new();

    for index in 0..count {
        let entry_off = index
            .checked_mul(entry_size)
            .and_then(|entries| entries_off.checked_add(entries))
            .ok_or_else(|| format!("address {index} entry offset overflows"))?;
        debug_assert!(entry_off
            .checked_add(entry_size)
            .is_some_and(|end| end <= len));

        let entry =
            unsafe { ptr::read_unaligned(base.add(entry_off) as *const ffi::SOCKET_ADDRESS) };

        let declared = entry.iSockaddrLength;
        if declared < 0 {
            return Err(format!(
                "address {index} declares a negative sockaddr length {declared}"
            ));
        }
        let sockaddr_len = declared as usize;
        if entry.lpSockaddr.is_null() {
            return Err(format!("address {index} has a null sockaddr pointer"));
        }
        if sockaddr_len < family_size {
            return Err(format!(
                "address {index} sockaddr length {sockaddr_len} is too small to hold an address family"
            ));
        }

        let sockaddr = entry.lpSockaddr as *const u8;
        let offset = (sockaddr as usize).checked_sub(base_addr).ok_or_else(|| {
            format!("address {index} sockaddr pointer lies before the address list buffer")
        })?;
        let sockaddr_end = offset.checked_add(sockaddr_len).ok_or_else(|| {
            format!("address {index} sockaddr range of {sockaddr_len} bytes overflows")
        })?;
        if sockaddr_end > len {
            return Err(format!(
                "address {index} sockaddr range [{offset}, {sockaddr_end}) lies outside the {len} byte address list buffer"
            ));
        }

        let family: ffi::ADDRESS_FAMILY = unsafe {
            ptr::read_unaligned(
                sockaddr.add(core::mem::offset_of!(ffi::sockaddr, sa_family))
                    as *const ffi::ADDRESS_FAMILY,
            )
        };

        let address = match family as i32 {
            ffi::AF_INET => {
                let expected = core::mem::size_of::<ffi::sockaddr_in>();
                if sockaddr_len < expected {
                    return Err(format!(
                        "address {index} is AF_INET but its sockaddr length {sockaddr_len} is shorter than {expected}"
                    ));
                }
                let port = unsafe {
                    u16::from_be(ptr::read_unaligned(
                        sockaddr.add(core::mem::offset_of!(ffi::sockaddr_in, sin_port))
                            as *const u16,
                    ))
                };
                let raw_addr = unsafe {
                    ptr::read_unaligned(
                        sockaddr.add(core::mem::offset_of!(ffi::sockaddr_in, sin_addr))
                            as *const u32,
                    )
                };
                // `S_addr` holds the octets in network order; normalise to the
                // numeric IPv4 value std expects.
                let ip = Ipv4Addr::from(u32::from_be(raw_addr));
                SocketAddr::V4(SocketAddrV4::new(ip, port))
            }
            ffi::AF_INET6 => {
                let expected = core::mem::size_of::<ffi::sockaddr_in6>();
                if sockaddr_len < expected {
                    return Err(format!(
                        "address {index} is AF_INET6 but its sockaddr length {sockaddr_len} is shorter than {expected}"
                    ));
                }
                let port = unsafe {
                    u16::from_be(ptr::read_unaligned(
                        sockaddr.add(core::mem::offset_of!(ffi::sockaddr_in6, sin6_port))
                            as *const u16,
                    ))
                };
                let flowinfo = unsafe {
                    ptr::read_unaligned(
                        sockaddr.add(core::mem::offset_of!(ffi::sockaddr_in6, sin6_flowinfo))
                            as *const ffi::ULONG,
                    )
                };
                let mut octets = [0u8; 16];
                unsafe {
                    ptr::copy_nonoverlapping(
                        sockaddr.add(core::mem::offset_of!(ffi::sockaddr_in6, sin6_addr)),
                        octets.as_mut_ptr(),
                        octets.len(),
                    );
                }
                let scope_id = unsafe {
                    ptr::read_unaligned(
                        sockaddr.add(core::mem::offset_of!(ffi::sockaddr_in6, sin6_scope_id))
                            as *const ffi::ULONG,
                    )
                };
                SocketAddr::V6(SocketAddrV6::new(
                    Ipv6Addr::from(octets),
                    port,
                    flowinfo,
                    scope_id,
                ))
            }
            other => {
                return Err(format!(
                    "address {index} has unsupported address family {other}"
                ))
            }
        };

        addresses.push(address);
    }

    Ok(addresses)
}

// ---------------------------------------------------------------------------
// Tests: address-list parsing against synthetic provider buffers
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use core::mem::size_of;

    enum Blob {
        V4 {
            octets: [u8; 4],
            port: u16,
        },
        V6 {
            octets: [u8; 16],
            port: u16,
            flowinfo: u32,
            scope_id: u32,
        },
    }

    impl Blob {
        fn len(&self) -> usize {
            match self {
                Blob::V4 { .. } => size_of::<ffi::sockaddr_in>(),
                Blob::V6 { .. } => size_of::<ffi::sockaddr_in6>(),
            }
        }

        fn write(&self, bytes: &mut [u8], at: usize) {
            match *self {
                Blob::V4 { octets, port } => {
                    bytes[at..at + 2].copy_from_slice(&(ffi::AF_INET as u16).to_ne_bytes());
                    bytes[at + 2..at + 4].copy_from_slice(&port.to_be_bytes());
                    bytes[at + 4..at + 8].copy_from_slice(&octets);
                }
                Blob::V6 {
                    octets,
                    port,
                    flowinfo,
                    scope_id,
                } => {
                    bytes[at..at + 2].copy_from_slice(&(ffi::AF_INET6 as u16).to_ne_bytes());
                    bytes[at + 2..at + 4].copy_from_slice(&port.to_be_bytes());
                    bytes[at + 4..at + 8].copy_from_slice(&flowinfo.to_ne_bytes());
                    bytes[at + 8..at + 24].copy_from_slice(&octets);
                    bytes[at + 24..at + 28].copy_from_slice(&scope_id.to_ne_bytes());
                }
            }
        }
    }

    /// Builds a synthetic `SOCKET_ADDRESS_LIST` whose entry pointers point
    /// into the same buffer, exactly as a provider lays it out.
    fn build(blobs: &[Blob]) -> Vec<u8> {
        let entries_off = core::mem::offset_of!(ffi::SOCKET_ADDRESS_LIST, Address);
        let entry_size = size_of::<ffi::SOCKET_ADDRESS>();
        let mut offsets = Vec::with_capacity(blobs.len());
        let mut total = entries_off + blobs.len() * entry_size;
        for blob in blobs {
            offsets.push(total);
            total += blob.len();
        }

        let mut bytes = vec![0u8; total];
        bytes[0..4].copy_from_slice(&(blobs.len() as i32).to_ne_bytes());
        for (blob, &at) in blobs.iter().zip(offsets.iter()) {
            blob.write(&mut bytes, at);
        }

        let base = bytes.as_mut_ptr();
        for (index, (&at, blob)) in offsets.iter().zip(blobs.iter()).enumerate() {
            let entry = ffi::SOCKET_ADDRESS {
                lpSockaddr: unsafe { base.add(at) } as *mut ffi::SOCKADDR,
                iSockaddrLength: blob.len() as ffi::INT,
            };
            unsafe {
                ptr::write_unaligned(
                    base.add(entries_off + index * entry_size) as *mut ffi::SOCKET_ADDRESS,
                    entry,
                );
            }
        }

        bytes
    }

    unsafe fn parse(bytes: &[u8]) -> Result<Vec<SocketAddr>, String> {
        let count = unsafe { read_address_count(bytes.as_ptr(), bytes.len()) }?;
        unsafe { parse_address_list(bytes.as_ptr(), bytes.len(), count) }
    }

    fn entry(bytes: &mut [u8], index: usize) -> *mut ffi::SOCKET_ADDRESS {
        let entries_off = core::mem::offset_of!(ffi::SOCKET_ADDRESS_LIST, Address);
        unsafe {
            bytes
                .as_mut_ptr()
                .add(entries_off + index * size_of::<ffi::SOCKET_ADDRESS>())
                as *mut ffi::SOCKET_ADDRESS
        }
    }

    #[test]
    fn parses_ipv4_address() {
        let bytes = build(&[Blob::V4 {
            octets: [192, 168, 1, 7],
            port: 4791,
        }]);
        let list = unsafe { parse(&bytes) }.expect("valid IPv4 list");
        assert_eq!(
            list,
            vec![SocketAddr::V4(SocketAddrV4::new(
                Ipv4Addr::new(192, 168, 1, 7),
                4791
            ))]
        );
        assert_eq!(list[0].to_string(), "192.168.1.7:4791");
    }

    #[test]
    fn parses_scoped_ipv6_address() {
        let mut octets = [0u8; 16];
        octets[0] = 0xfe;
        octets[1] = 0x80;
        octets[15] = 0x01;
        let bytes = build(&[Blob::V6 {
            octets,
            port: 4420,
            flowinfo: 0,
            scope_id: 17,
        }]);
        let list = unsafe { parse(&bytes) }.expect("valid IPv6 list");
        let expected = SocketAddr::V6(SocketAddrV6::new(
            Ipv6Addr::new(0xfe80, 0, 0, 0, 0, 0, 0, 1),
            4420,
            0,
            17,
        ));
        assert_eq!(list, vec![expected]);
        assert_eq!(list[0].to_string(), "[fe80::1%17]:4420");
        match list[0] {
            SocketAddr::V6(v6) => assert_eq!(v6.scope_id(), 17),
            SocketAddr::V4(_) => panic!("expected IPv6"),
        }
    }

    #[test]
    fn keeps_provider_order() {
        let bytes = build(&[
            Blob::V4 {
                octets: [10, 0, 0, 1],
                port: 1,
            },
            Blob::V4 {
                octets: [10, 0, 0, 2],
                port: 2,
            },
        ]);
        let list = unsafe { parse(&bytes) }.unwrap();
        assert_eq!(
            list,
            vec![
                SocketAddr::V4(SocketAddrV4::new(Ipv4Addr::new(10, 0, 0, 1), 1)),
                SocketAddr::V4(SocketAddrV4::new(Ipv4Addr::new(10, 0, 0, 2), 2)),
            ]
        );
    }

    #[test]
    fn empty_list_is_a_success() {
        let bytes = build(&[]);
        let list = unsafe { parse(&bytes) }.expect("empty list is not an error");
        assert!(list.is_empty());
    }

    #[test]
    fn rejects_buffer_too_small_for_the_count() {
        let bytes = build(&[]);
        let err = unsafe { parse(&bytes[..2]) }.unwrap_err();
        assert!(err.contains("too small"), "{err}");
    }

    #[test]
    fn rejects_negative_address_count() {
        let mut bytes = build(&[]);
        bytes[0..4].copy_from_slice(&(-1i32).to_ne_bytes());
        let err = unsafe { parse(&bytes) }.unwrap_err();
        assert!(err.contains("negative address count"), "{err}");
    }

    #[test]
    fn rejects_truncated_entry_table() {
        let bytes = build(&[
            Blob::V4 {
                octets: [10, 0, 0, 1],
                port: 1,
            },
            Blob::V4 {
                octets: [10, 0, 0, 2],
                port: 2,
            },
        ]);
        let entries_off = core::mem::offset_of!(ffi::SOCKET_ADDRESS_LIST, Address);
        let truncated = entries_off + size_of::<ffi::SOCKET_ADDRESS>();
        let err = unsafe { parse(&bytes[..truncated]) }.unwrap_err();
        assert!(err.contains("truncated"), "{err}");
    }

    #[test]
    fn rejects_sockaddr_pointer_past_the_buffer() {
        let mut bytes = build(&[Blob::V4 {
            octets: [10, 0, 0, 1],
            port: 7,
        }]);
        let len = bytes.len();
        let slot = entry(&mut bytes, 0);
        let base = bytes.as_mut_ptr();
        unsafe {
            (*slot).lpSockaddr = base.add(len) as *mut ffi::SOCKADDR;
        }
        let err = unsafe { parse(&bytes) }.unwrap_err();
        assert!(err.contains("outside"), "{err}");
    }

    #[test]
    fn rejects_sockaddr_pointer_before_the_buffer() {
        let mut bytes = build(&[Blob::V4 {
            octets: [10, 0, 0, 1],
            port: 7,
        }]);
        let slot = entry(&mut bytes, 0);
        let base = bytes.as_ptr();
        unsafe {
            (*slot).lpSockaddr = base.wrapping_sub(1) as *mut ffi::SOCKADDR;
        }
        let err = unsafe { parse(&bytes) }.unwrap_err();
        assert!(err.contains("before"), "{err}");
    }

    #[test]
    fn rejects_sockaddr_length_past_the_buffer_end() {
        let mut bytes = build(&[Blob::V4 {
            octets: [10, 0, 0, 1],
            port: 7,
        }]);
        let slot = entry(&mut bytes, 0);
        unsafe {
            (*slot).iSockaddrLength = 64;
        }
        let err = unsafe { parse(&bytes) }.unwrap_err();
        assert!(err.contains("outside"), "{err}");
    }

    #[test]
    fn rejects_short_sockaddr_length() {
        let mut bytes = build(&[Blob::V4 {
            octets: [10, 0, 0, 1],
            port: 7,
        }]);
        let slot = entry(&mut bytes, 0);
        unsafe {
            (*slot).iSockaddrLength = 8;
        }
        let err = unsafe { parse(&bytes) }.unwrap_err();
        assert!(err.contains("shorter"), "{err}");
    }

    #[test]
    fn rejects_unknown_address_family() {
        let mut bytes = build(&[Blob::V4 {
            octets: [10, 0, 0, 1],
            port: 7,
        }]);
        let slot = entry(&mut bytes, 0);
        let family = unsafe { (*slot).lpSockaddr as *mut u16 };
        unsafe {
            ptr::write_unaligned(family, 99u16);
        }
        let err = unsafe { parse(&bytes) }.unwrap_err();
        assert!(err.contains("address family 99"), "{err}");
    }

    #[test]
    fn ipv4_sockaddr_uses_network_order() {
        let sockaddr = ipv4_sockaddr(SocketAddrV4::new(Ipv4Addr::new(10, 1, 2, 3), 4420));
        assert_eq!(sockaddr.sin_family, ffi::AF_INET as ffi::ADDRESS_FAMILY);
        assert_eq!(sockaddr.sin_port.to_ne_bytes(), 4420u16.to_be_bytes());
        assert_eq!(sockaddr.sin_addr.S_addr.to_ne_bytes(), [10, 1, 2, 3]);
        assert_eq!(sockaddr.sin_zero, [0; 8]);
    }

    #[test]
    fn sockaddr_buffer_selects_the_matching_length() {
        let v4 = SockaddrBuf::new(SocketAddr::V4(SocketAddrV4::new(
            Ipv4Addr::new(192, 0, 2, 10),
            7000,
        )));
        assert_eq!(v4.len(), size_of::<ffi::sockaddr_in>() as ffi::SIZE_T);
        let family = unsafe { ptr::read_unaligned(v4.as_sockaddr() as *const ffi::ADDRESS_FAMILY) };
        assert_eq!(family, ffi::AF_INET as ffi::ADDRESS_FAMILY);

        let v6 = SockaddrBuf::new(SocketAddr::V6(SocketAddrV6::new(
            Ipv6Addr::new(0xfe80, 0, 0, 0, 0, 0, 0, 1),
            7000,
            0,
            17,
        )));
        assert_eq!(v6.len(), size_of::<ffi::sockaddr_in6>() as ffi::SIZE_T);
        let family = unsafe { ptr::read_unaligned(v6.as_sockaddr() as *const ffi::ADDRESS_FAMILY) };
        assert_eq!(family, ffi::AF_INET6 as ffi::ADDRESS_FAMILY);
    }
}
