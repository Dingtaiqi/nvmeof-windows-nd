// SPDX-License-Identifier: Apache-2.0
//! C ABI for the namespace file backend.
//!
//! This is the opt-in bridge used by `f5_interop.cpp` when it is built with
//! `F5_RUST_FILE_BACKEND`.  It exposes only the operations the C++ target needs
//! to replace its own file handling: open, positional read/write, zero, flush
//! and close.
//!
//! The handle is opaque to C++.  The path is UTF-16 (the namespace image is
//! opened with the wide Win32 path, never an ANSI/short-name path) and
//! `path_len` counts UTF-16 code units, not bytes and not the terminating NUL.
//! A path containing an interior NUL is rejected rather than silently
//! truncated.
//!
//! Every entry point catches panics to stop Rust unwinding at the ABI.  The
//! read and write calls operate directly on the caller's buffer, so the hot
//! I/O path has no staging copy, and no buffer is retained by the handle.

use std::ffi::OsString;
use std::os::windows::ffi::OsStringExt;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::PathBuf;
use std::ptr;
use std::slice;

use crate::namespace::Namespace;

/// Opaque to C++; the only thing the caller may do with it is pass it back.
pub struct F5File {
    namespace: Namespace,
}

const OK: i32 = 0;
const ERR_ARGUMENT: i32 = -1;
const ERR_IO: i32 = -2;

/// Contain a panic before it can escape into C++.
fn guarded(body: impl FnOnce() -> i32) -> i32 {
    match catch_unwind(AssertUnwindSafe(body)) {
        Ok(code) => code,
        Err(_) => ERR_IO,
    }
}

fn aligned<T>(pointer: *const T) -> bool {
    pointer.is_aligned()
}

/// Open or create the namespace image.
///
/// All outputs are required.  On any failure `*out_file` is set to null; the
/// remaining outputs are written only on success.  `out_uuid` must point at 16
/// writable bytes.
///
/// # Safety
/// `path` must point at `path_len` readable UTF-16 code units.  Every output
/// pointer must be non-null, aligned and writable for its type; `out_uuid` must
/// be writable for 16 bytes.
#[no_mangle]
pub unsafe extern "C" fn f5file_open(
    path: *const u16,
    path_len: usize,
    out_file: *mut *mut F5File,
    out_size: *mut u64,
    out_uuid: *mut u8,
) -> i32 {
    guarded(|| {
        if out_file.is_null() || !aligned(out_file) {
            return ERR_ARGUMENT;
        }
        unsafe { *out_file = ptr::null_mut() };

        if out_size.is_null() || !aligned(out_size) || out_uuid.is_null() {
            return ERR_ARGUMENT;
        }

        if path.is_null() || path_len == 0 || path_len > 32_767 || !aligned(path) {
            return ERR_ARGUMENT;
        }
        let wide = unsafe { slice::from_raw_parts(path, path_len) };
        if wide.contains(&0) {
            return ERR_ARGUMENT;
        }
        let image = PathBuf::from(OsString::from_wide(wide));

        let namespace = match Namespace::open(&image) {
            Ok(namespace) => namespace,
            Err(_) => return ERR_IO,
        };
        let size = namespace.size;
        let uuid = namespace.uuid;

        let handle = Box::into_raw(Box::new(F5File { namespace }));
        unsafe {
            *out_file = handle;
            *out_size = size;
            ptr::copy_nonoverlapping(uuid.as_ptr(), out_uuid, uuid.len());
        }
        OK
    })
}

/// Read exactly `len` bytes into the caller's buffer, with no intermediate copy.
///
/// # Safety
/// `file` must be a handle returned by `f5file_open`.  When `len` is non-zero,
/// `data` must be writable for `len` bytes.
#[no_mangle]
pub unsafe extern "C" fn f5file_read(
    file: *mut F5File,
    offset: u64,
    data: *mut u8,
    len: usize,
) -> i32 {
    guarded(|| {
        if file.is_null() || len > isize::MAX as usize || (len != 0 && data.is_null()) {
            return ERR_ARGUMENT;
        }
        let namespace = unsafe { &(*file).namespace };
        let mut empty = [0u8; 0];
        let buffer: &mut [u8] = if len == 0 {
            &mut empty
        } else {
            unsafe { slice::from_raw_parts_mut(data, len) }
        };
        match namespace.read_into(offset, buffer) {
            Ok(()) => OK,
            Err(_) => ERR_IO,
        }
    })
}

/// Write `len` bytes from the caller's buffer, with no intermediate copy.
///
/// # Safety
/// `file` must be a handle returned by `f5file_open`.  When `len` is non-zero,
/// `data` must be readable for `len` bytes.
#[no_mangle]
pub unsafe extern "C" fn f5file_write(
    file: *mut F5File,
    offset: u64,
    data: *const u8,
    len: usize,
) -> i32 {
    guarded(|| {
        if file.is_null() || len > isize::MAX as usize || (len != 0 && data.is_null()) {
            return ERR_ARGUMENT;
        }
        let namespace = unsafe { &(*file).namespace };
        let empty = [0u8; 0];
        let buffer: &[u8] = if len == 0 {
            &empty
        } else {
            unsafe { slice::from_raw_parts(data, len) }
        };
        match namespace.write(offset, buffer) {
            Ok(()) => OK,
            Err(_) => ERR_IO,
        }
    })
}

/// Zero `len` bytes using the same small-image write / large-image deallocate
/// split as the C++ backend.
///
/// # Safety
/// `file` must be a handle returned by `f5file_open`.
#[no_mangle]
pub unsafe extern "C" fn f5file_zero(file: *mut F5File, offset: u64, len: u64) -> i32 {
    guarded(|| {
        if file.is_null() {
            return ERR_ARGUMENT;
        }
        let namespace = unsafe { &(*file).namespace };
        match namespace.zero(offset, len) {
            Ok(()) => OK,
            Err(_) => ERR_IO,
        }
    })
}

/// Flush the namespace image to the medium (FlushFileBuffers semantics).
///
/// # Safety
/// `file` must be a handle returned by `f5file_open`.
#[no_mangle]
pub unsafe extern "C" fn f5file_flush(file: *mut F5File) -> i32 {
    guarded(|| {
        if file.is_null() {
            return ERR_ARGUMENT;
        }
        let namespace = unsafe { &(*file).namespace };
        match namespace.sync() {
            Ok(()) => OK,
            Err(_) => ERR_IO,
        }
    })
}

/// Close the handle.  A null handle is accepted and ignored, so teardown is
/// idempotent from C++.
///
/// # Safety
/// `file` must be null or a handle returned by `f5file_open` that has not
/// already been closed.
#[no_mangle]
pub unsafe extern "C" fn f5file_close(file: *mut F5File) {
    if file.is_null() {
        return;
    }
    let _ = catch_unwind(AssertUnwindSafe(|| unsafe {
        drop(Box::from_raw(file));
    }));
}
