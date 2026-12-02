// SPDX-License-Identifier: Apache-2.0
//! Polling and context-specific waits share one buffer per F5 queue.

use nd_transport::{
    IND2CompletionQueue, ND2_RESULT, ND_INSUFFICIENT_RESOURCES, ND_TIMEOUT, ND_UNSUCCESSFUL,
};
use std::collections::VecDeque;
use std::ffi::c_void;
use std::time::{Duration, Instant};

pub struct Completions {
    skipped: VecDeque<ND2_RESULT>,
    limit: usize,
    batch: [ND2_RESULT; 8],
    next: usize,
    end: usize,
}

impl Completions {
    // Called only for a live CQ on its serialized polling thread.
    unsafe fn next_result(
        &mut self,
        cq: *mut IND2CompletionQueue,
        batch: bool,
    ) -> Option<ND2_RESULT> {
        if self.next == self.end {
            self.next = 0;
            let capacity = if batch { self.batch.len() } else { 1 };
            self.end = unsafe {
                ((*(*cq).lpVtbl).GetResults)(cq.cast(), self.batch.as_mut_ptr(), capacity as u32)
            } as usize;
        }
        if self.next == self.end {
            return None;
        }
        let result = self.batch[self.next];
        self.next += 1;
        Some(result)
    }
}

#[no_mangle]
pub extern "C" fn f5_cq_new(depth: u32) -> *mut Completions {
    Box::into_raw(Box::new(Completions {
        skipped: VecDeque::with_capacity(depth as usize),
        limit: depth as usize,
        // SDK result records contain only integer, transparent integer and raw pointer fields.
        batch: unsafe { std::mem::zeroed() },
        next: 0,
        end: 0,
    }))
}

/// # Safety
/// `state` is the unique handle returned by f5_cq_new, released exactly once.
#[no_mangle]
pub unsafe extern "C" fn f5_cq_free(state: *mut Completions) {
    unsafe { drop(Box::from_raw(state)) };
}

/// # Safety
/// Caller has exclusive access after detaching the previous CQ.
#[no_mangle]
pub unsafe extern "C" fn f5_cq_clear(state: &mut Completions) {
    state.skipped.clear();
    state.next = 0;
    state.end = 0;
}

/// # Safety
/// Caller owns the live state and serializes access with polling.
#[no_mangle]
pub unsafe extern "C" fn f5_cq_empty(state: &Completions) -> u8 {
    u8::from(state.next == state.end && state.skipped.is_empty())
}

/// # Safety
/// Caller exclusively owns the state, the optional CQ is live for the call
/// and `out` can receive one SDK result.
#[no_mangle]
pub unsafe extern "C" fn f5_cq_poll(
    state: &mut Completions,
    cq: *mut IND2CompletionQueue,
    out: *mut ND2_RESULT,
    batch: u8,
) -> u8 {
    if cq.is_null() || out.is_null() {
        return 0;
    }
    let result = state
        .skipped
        .pop_front()
        .or_else(|| unsafe { state.next_result(cq, batch != 0) });
    if let Some(result) = result {
        unsafe { out.write(result) };
        return 1;
    }
    0
}

/// # Safety
/// Same CQ and ownership requirements as f5_cq_poll. A null output discards
/// the matched result. Contexts are opaque cookies and are never dereferenced.
#[no_mangle]
pub unsafe extern "C" fn f5_cq_reap(
    state: &mut Completions,
    cq: *mut IND2CompletionQueue,
    expect: *mut c_void,
    out: *mut ND2_RESULT,
    timeout_ms: u32,
) -> i32 {
    if cq.is_null() {
        return ND_UNSUCCESSFUL;
    }
    let matches = |r: &ND2_RESULT| expect.is_null() || r.RequestContext == expect;
    let saved = state
        .skipped
        .iter()
        .position(matches)
        .and_then(|i| state.skipped.remove(i));
    let result = if let Some(saved) = saved {
        saved
    } else {
        let start = Instant::now();
        let timeout = Duration::from_millis(u64::from(timeout_ms));
        loop {
            // Keep the next CQE in the batch/provider if it cannot be saved.
            if state.skipped.len() == state.limit {
                return ND_INSUFFICIENT_RESOURCES;
            }
            if let Some(r) = unsafe { state.next_result(cq, false) } {
                if matches(&r) {
                    break r;
                }
                state.skipped.push_back(r);
            } else if start.elapsed() >= timeout {
                return ND_TIMEOUT;
            } else {
                std::thread::yield_now();
            }
        }
    };
    if !out.is_null() {
        unsafe { out.write(result) };
    }
    result.Status
}
