// SPDX-License-Identifier: Apache-2.0
//! Standard-library-only NVMe-oF target for the F5 loopback fixture.
//!
//! `protocol` owns command semantics, controller state and the namespace file.
//! `transport` owns framing, the CM hello and the socket.  Nothing in `protocol`
//! knows that a socket exists.
//! With `nd-probe`, the native F5 binary also links the target I/O ring ABI.

// The namespace identity is built from Windows file IDs and hashed with CNG;
// there is no portable fallback, by design.
#[cfg(not(windows))]
compile_error!("f5-target is Windows-only: namespace identity uses Windows file IDs and CNG");

#[cfg(feature = "nd-probe")]
mod completions;
pub mod file_backend;
#[cfg(feature = "nd-probe")]
mod io_ring;
pub mod namespace;
mod namespace_io;
pub mod protocol;
pub mod transport;

/// # Safety
/// The F5 caller owns a live IND2Adapter until the registration check returns.
#[cfg(feature = "nd-probe")]
#[no_mangle]
pub unsafe extern "C" fn f5_nd_registration_fits(
    adapter: *mut std::ffi::c_void,
    bytes: usize,
) -> i32 {
    i32::from(unsafe { nd_transport::registration_fits(adapter, bytes) })
}

/// # Safety
/// The STag caller owns a live IND2Adapter until the diagnostic returns.
#[cfg(feature = "nd-probe")]
#[no_mangle]
pub unsafe extern "C" fn f5_nd_describe_window(adapter: *mut std::ffi::c_void, bytes: usize) {
    unsafe { nd_transport::describe_test_window(adapter, bytes) }
}
