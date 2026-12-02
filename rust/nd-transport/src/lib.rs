// SPDX-License-Identifier: Apache-2.0
#[cfg(feature = "cli")]
pub mod bench;
#[cfg(feature = "cli")]
pub mod discovery;
#[cfg(feature = "cli")]
pub mod endpoint;
mod ffi;
pub use ffi::{
    IND2CompletionQueue, IND2QueuePair, ND2_RESULT, ND2_SGE, ND_INSUFFICIENT_RESOURCES,
    ND_INVALID_PARAMETER, ND_PENDING, ND_SUCCESS, ND_TIMEOUT, ND_UNSUCCESSFUL,
};
#[cfg(feature = "cli")]
pub mod report;

// The F5 target borrows an adapter already opened by its C++ caller.
pub(crate) unsafe fn query_raw(
    adapter: *mut ffi::IND2Adapter,
) -> Result<ffi::ND2_ADAPTER_INFO, String> {
    if adapter.is_null() {
        return Err("IND2Adapter pointer is null".to_owned());
    }
    let vtbl = unsafe { (*adapter).lpVtbl };
    if vtbl.is_null() {
        return Err("IND2Adapter vtable pointer is null".to_owned());
    }

    let expected = core::mem::size_of::<ffi::ND2_ADAPTER_INFO>();
    let mut info: ffi::ND2_ADAPTER_INFO = unsafe { core::mem::zeroed() };
    info.InfoVersion = ffi::ND_VERSION_2;
    let mut cb: ffi::ULONG = expected as ffi::ULONG;

    let hr = unsafe { ((*vtbl).Query)(adapter as *mut ffi::c_void, &mut info, &mut cb) };
    if hr != ffi::ND_SUCCESS {
        return Err(format!("IND2Adapter::Query failed: 0x{hr:08X}"));
    }
    if info.InfoVersion != ffi::ND_VERSION_2 {
        return Err(format!(
            "IND2Adapter::Query returned InfoVersion 0x{:08X}, expected 0x{:08X}",
            info.InfoVersion,
            ffi::ND_VERSION_2
        ));
    }
    let written = cb as usize;
    if written < expected {
        return Err(format!(
            "IND2Adapter::Query returned {written} bytes of adapter info, expected at least {expected}"
        ));
    }

    Ok(info)
}

/// Checks the registered-region ceiling on an already-open NDv2 adapter.
/// # Safety
/// `adapter` must refer to a live IND2Adapter for the duration of the call.
pub unsafe fn registration_fits(adapter: *mut std::ffi::c_void, bytes: usize) -> bool {
    use std::io::Write;
    let mut log = std::io::stdout().lock();
    match unsafe { query_raw(adapter.cast()) } {
        Ok(info) => {
            let _ = writeln!(
                log,
                "  adapter: maxRegistration={} MiB maxWindow={} MiB maxTransfer={} MiB",
                info.MaxRegistrationSize >> 20,
                info.MaxWindowSize >> 20,
                info.MaxTransferLength >> 20
            );
            if bytes > info.MaxRegistrationSize {
                let _ = writeln!(
                    log,
                    "  registration requires {bytes} bytes, adapter limit {} bytes",
                    info.MaxRegistrationSize
                );
                return false;
            }
        }
        Err(reason) => {
            // Legacy providers can fail Query and still accept Register.
            let _ = writeln!(
                log,
                "  adapter query unavailable ({reason}), attempting Register"
            );
        }
    }
    true
}

/// Logs the adapter capability block used by the STag window test.
/// # Safety
/// `adapter` must refer to a live IND2Adapter for the duration of the call.
pub unsafe fn describe_test_window(adapter: *mut std::ffi::c_void, window_bytes: usize) {
    use std::io::Write;
    let mut log = std::io::stdout().lock();
    match unsafe { query_raw(adapter.cast()) } {
        Ok(info) => {
            let _ = writeln!(
                log,
                "  adapter: MaxReg={} MiB  MaxWindow={} MiB  MaxXfer={} KiB",
                info.MaxRegistrationSize >> 20,
                info.MaxWindowSize >> 20,
                info.MaxTransferLength >> 10
            );
            let _ = writeln!(
                log,
                "           MaxInboundReadLimit={}  MaxOutboundReadLimit={}",
                info.MaxInboundReadLimit, info.MaxOutboundReadLimit
            );
            let _ = writeln!(
                log,
                "           MaxCallerData={}  MaxCalleeData={}  MaxReadSge={}  flags=0x{:X}",
                info.MaxCallerData, info.MaxCalleeData, info.MaxReadSge, info.AdapterFlags
            );
            if info.MaxWindowSize < window_bytes {
                let _ = writeln!(
                    log,
                    "  WARNING: adapter MaxWindowSize ({}) < test window ({})",
                    info.MaxWindowSize, window_bytes
                );
            }
        }
        Err(reason) => {
            // Capability reporting is advisory: the probe continues either way.
            let _ = writeln!(log, "  adapter Query failed: {reason}");
        }
    }
}
