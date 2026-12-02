// SPDX-License-Identifier: Apache-2.0
//! Submission side of the native F5 target I/O queue. The C++ controller owns
//! the QP and registered memory until outstanding requests have drained.

use crate::protocol::Status;
use nd_transport::{
    IND2QueuePair, ND2_SGE, ND_INVALID_PARAMETER, ND_PENDING, ND_SUCCESS, ND_TIMEOUT,
};
use std::ffi::c_void;

#[repr(C)]
#[derive(Clone, Copy)]
pub struct IoBuffer {
    address: *mut u8,
    context: usize,
}

impl IoBuffer {
    fn sge(self, token: u32, bytes: u32) -> ND2_SGE {
        ND2_SGE {
            Buffer: self.address.cast(),
            BufferLength: bytes,
            MemoryRegionToken: token,
        }
    }
}

// Same convention as the C++ ndOk: PENDING and TIMEOUT are positive HRESULTs.
fn posted(hr: i32) -> bool {
    hr >= 0 && hr != ND_PENDING && hr != ND_TIMEOUT
}

/// # Safety
/// The caller owns a live QP and a writable registered range of count * 64
/// bytes. Contexts [first.context, first.context + count) belong to this QP.
#[no_mangle]
pub unsafe extern "C" fn f5_io_receive(
    qp: *mut IND2QueuePair,
    token: u32,
    first: IoBuffer,
    count: u32,
) -> i32 {
    if qp.is_null() || first.address.is_null() || count == 0 {
        return ND_INVALID_PARAMETER;
    }
    let vtbl = unsafe { &*(*qp).lpVtbl };
    for i in 0..count as usize {
        let slot = IoBuffer {
            address: unsafe { first.address.add(i * 64) },
            context: first.context + i,
        };
        let sge = slot.sge(token, 64);
        let hr = unsafe { (vtbl.Receive)(qp.cast(), slot.context as *mut c_void, &sge, 1) };
        if !posted(hr) {
            return hr;
        }
    }
    ND_SUCCESS
}

/// # Safety
/// The QP and local buffer are valid for this request until its completion.
/// A host WRITE reads from the peer into local memory and a host READ writes
/// local data to the peer. wire_key is the unmodified key from the capsule.
#[no_mangle]
pub unsafe extern "C" fn f5_io_transfer(
    qp: *mut IND2QueuePair,
    token: u32,
    local: IoBuffer,
    bytes: u32,
    remote_address: u64,
    wire_key: u32,
    host_write: u8,
) -> i32 {
    if qp.is_null() || local.address.is_null() || bytes == 0 {
        return ND_INVALID_PARAMETER;
    }
    let vtbl = unsafe { &*(*qp).lpVtbl };
    let transfer = if host_write != 0 {
        vtbl.Read
    } else {
        vtbl.Write
    };
    let sge = local.sge(token, bytes);
    // Match the WinOF key convention of the reference path. The VA is unchanged.
    unsafe {
        transfer(
            qp.cast(),
            local.context as *mut c_void,
            &sge,
            1,
            remote_address,
            wire_key.swap_bytes(),
            0,
        )
    }
}

/// # Safety
/// The QP, 64-byte capsule slot and 16-byte reply slot belong to the same live
/// queue. The caller owns the reply slot for encoding and through SEND completion.
#[no_mangle]
pub unsafe extern "C" fn f5_io_reply(
    qp: *mut IND2QueuePair,
    token: u32,
    capsule: IoBuffer,
    reply: IoBuffer,
    cid: u16,
    sct: u8,
    sc: u8,
    dnr: u8,
) -> i32 {
    if reply.address.is_null() {
        return ND_INVALID_PARAMETER;
    }
    let status = Status {
        sct,
        sc,
        dnr: dnr != 0,
    };
    let cqe = status.completion(cid, 0);
    // A host can send its next command as soon as it sees the response.
    let hr = unsafe { f5_io_receive(qp, token, capsule, 1) };
    if !posted(hr) {
        return hr;
    }
    unsafe { reply.address.cast::<[u8; 16]>().write(cqe) };
    let sge = reply.sge(token, 16);
    unsafe { ((*(*qp).lpVtbl).Send)(qp.cast(), reply.context as *mut c_void, &sge, 1, 0) }
}
