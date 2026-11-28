// SPDX-License-Identifier: Apache-2.0
//! Standard-library-only NVMe-oF target for the F5 loopback fixture.
//!
//! `protocol` owns command semantics, controller state and the namespace file.
//! `transport` owns framing, the CM hello and the socket.  Nothing in `protocol`
//! knows that a socket exists.

// The namespace identity is built from Windows file IDs and hashed with CNG;
// there is no portable fallback, by design.
#[cfg(not(windows))]
compile_error!("f5-target is Windows-only: namespace identity uses Windows file IDs and CNG");

pub mod file_backend;
pub mod namespace;
mod namespace_io;
pub mod protocol;
pub mod transport;
