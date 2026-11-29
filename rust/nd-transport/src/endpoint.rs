// SPDX-License-Identifier: Apache-2.0

//! Windows NetworkDirect v2 endpoint with one queue pair and a shared completion queue.
//!
//! A page-aligned registered region contains independent send and receive slots.
//! Slot zero is armed before connecting. The benchmark posts the next batch of
//! receives before returning credit. Each send specifies a length within its slot.
//! Both peers negotiate zero read credits.
//!
//! Completions must match the queue-pair context, operation, direction and
//! outstanding slot. Only receive completions have a defined byte count.
//! Posted buffers and overlapped request storage stay live until the provider
//! returns ownership. If cancellation or draining exceeds the grace period,
//! the standalone benchmark exits before freeing provider-owned resources.

use core::ffi::c_void;
use core::marker::PhantomData;
use core::ptr::{self, NonNull};
use std::fmt;
use std::net::SocketAddrV4;
use std::time::Duration;

use crate::discovery::Adapter;
use crate::ffi;

/// Largest supported number of send slots and of receive slots.
pub const MAX_DEPTH: usize = 64;

/// Largest supported message in bytes.
pub const MAX_MESSAGE_LEN: usize = 1024 * 1024;

/// Slot layout alignment inside the registered region, in bytes.
const SLOT_ALIGN: usize = 4096;

/// How long a cancelled overlapped verb may take to finalize before the
/// process is failed stopped. The provider owns the `OVERLAPPED` until it
/// finalizes, so there is no safe way to continue past this point.
const CANCEL_GRACE_MS: u64 = 5_000;

/// Upper bound on draining completions after `Flush`.
const DRAIN_TOTAL_MS: u64 = 5_000;

/// How long draining may go without seeing a completion before it is
/// considered stalled.
const DRAIN_IDLE_MS: u64 = 500;

/// Completions reaped per `GetResults` call.
const RESULT_BATCH: usize = 16;

// ---------------------------------------------------------------------------
// Encoded completion contexts
// ---------------------------------------------------------------------------
//
// NDv2 echoes `RequestContext` (and the queue-pair context given to
// `CreateQueuePair`) verbatim in `ND2_RESULT`. Instead of handing the provider
// pointers into Rust objects, which would have to outlive both the provider and
// any move of the endpoint, this module hands it opaque encoded `u64` tokens.
// The tokens are never dereferenced by either side.
//
//   63..48  tag 0x4E44 ("ND")
//   47..40  kind (1 = Send, 2 = Receive, 3 = QueuePair)
//   39..16  reserved, must be zero
//   15..0   slot
//
const KEY_TAG_HI: u64 = 0x4E44;
const KEY_TAG: u64 = KEY_TAG_HI << 48;
const KEY_KIND_SHIFT: u64 = 40;
const KEY_KIND_SEND: u64 = 1;
const KEY_KIND_RECV: u64 = 2;
const KEY_KIND_QP: u64 = 3;
const KEY_SLOT_MASK: u64 = 0xFFFF;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Direction {
    Send,
    Recv,
}

#[derive(Clone, Copy)]
struct CompletionKey(u64);

impl CompletionKey {
    const fn with(kind: u64, slot: usize) -> Self {
        Self(KEY_TAG | (kind << KEY_KIND_SHIFT) | ((slot as u64) & KEY_SLOT_MASK))
    }

    const fn send(slot: usize) -> Self {
        Self::with(KEY_KIND_SEND, slot)
    }

    const fn recv(slot: usize) -> Self {
        Self::with(KEY_KIND_RECV, slot)
    }

    const fn qp() -> Self {
        Self::with(KEY_KIND_QP, 0)
    }

    fn as_context(self) -> *mut c_void {
        self.0 as usize as *mut c_void
    }

    fn raw(ctx: *mut c_void) -> u64 {
        ctx as usize as u64
    }

    fn decode(ctx: *mut c_void) -> Option<(Direction, usize)> {
        let raw = Self::raw(ctx);
        if raw >> 48 != KEY_TAG_HI {
            return None;
        }
        if (raw >> 16) & 0x00FF_FFFF != 0 {
            return None;
        }
        let kind = (raw >> KEY_KIND_SHIFT) & 0xFF;
        let slot = (raw & KEY_SLOT_MASK) as usize;
        match kind {
            KEY_KIND_SEND => Some((Direction::Send, slot)),
            KEY_KIND_RECV => Some((Direction::Recv, slot)),
            _ => None,
        }
    }
}

// ---------------------------------------------------------------------------
// Public configuration, errors and role
// ---------------------------------------------------------------------------

/// Which end of the connection this endpoint is.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Role {
    /// Connects to [`NativeConfig::peer`].
    Client,
    /// Binds `local`, listens, and accepts one connection.
    Listener,
}

/// Endpoint construction parameters.
///
/// `local` is always this process's own IPv4 address and port. For a client it
/// is the local adapter address the connector binds; for a listener it is the
/// address the listener binds. `peer` is `None` for the listener role.
#[derive(Clone, Debug)]
pub struct NativeConfig {
    /// Local IPv4 address and port to open/bind.
    pub local: SocketAddrV4,
    /// Remote IPv4 address and port; `None` means listen.
    pub peer: Option<SocketAddrV4>,
    /// Maximum send length and capacity of each receive slot.
    pub message_len: usize,
    /// Number of send slots and, separately, receive slots.
    pub depth: usize,
    /// Deadline for each individual progress step.
    pub timeout: Duration,
}

/// Everything this module can refuse to do, plus the HRESULTs it checked.
#[derive(Clone, Debug)]
pub enum EndpointError {
    /// A configuration value was outside the supported range.
    Config { field: &'static str, detail: String },
    /// The adapter reports a limit below what the configuration needs.
    Capability {
        what: &'static str,
        needed: u64,
        available: u64,
    },
    /// `Adapter::info` failed.
    Adapter(String),
    /// A checked ND verb returned something other than `ND_SUCCESS`.
    Hresult { op: &'static str, hr: ffi::HRESULT },
    /// A Win32 call failed.
    Win32 { op: &'static str, code: u32 },
    /// A progress deadline expired.
    Timeout { op: &'static str, ms: u64 },
    /// A progress deadline expired and the verb was cancelled.
    Canceled { op: &'static str },
    /// The operation requires a connection that was not established (or was
    /// already torn down).
    NotConnected,
    /// The operation does not apply to this endpoint's role.
    WrongRole { expected: &'static str },
    /// The endpoint is in the wrong state for the operation.
    State(&'static str),
    /// A slot was used in the wrong state.
    Slot { slot: usize, state: &'static str },
    /// The slot number is outside the configured depth.
    SlotOutOfRange { slot: usize, depth: usize },
    /// `recv_buf` was called before a receive completed on the slot.
    ReceiveNotReady { slot: usize },
    /// `wait_recv` was already called for the current completion.
    AlreadyReported { slot: usize },
    /// `post_recv` was called without the completion first being observed.
    CompletionNotObserved { slot: usize },
    /// The completion queue, provider or caller violated the contract. The
    /// endpoint is poisoned after this is reported.
    Protocol(String),
}

impl fmt::Display for EndpointError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Config { field, detail } => {
                write!(f, "invalid endpoint configuration ({field}): {detail}")
            }
            Self::Capability {
                what,
                needed,
                available,
            } => write!(
                f,
                "adapter capability {what} is {available}, but {needed} is required"
            ),
            Self::Adapter(message) => write!(f, "adapter query failed: {message}"),
            Self::Hresult { op, hr } => {
                write!(f, "{op} failed with HRESULT 0x{:08X}", *hr as u32)
            }
            Self::Win32 { op, code } => write!(f, "{op} failed with Win32 error {code}"),
            Self::Timeout { op, ms } => {
                write!(f, "{op} did not complete within {ms} ms")
            }
            Self::Canceled { op } => {
                write!(f, "{op} was cancelled after its deadline")
            }
            Self::NotConnected => write!(f, "endpoint is not connected"),
            Self::WrongRole { expected } => {
                write!(f, "operation requires the {expected} role")
            }
            Self::State(state) => write!(f, "invalid endpoint state: {state}"),
            Self::Slot { slot, state } => write!(f, "slot {slot}: {state}"),
            Self::SlotOutOfRange { slot, depth } => {
                write!(f, "slot {slot} is outside 0..{depth}")
            }
            Self::ReceiveNotReady { slot } => {
                write!(f, "receive slot {slot} has no completed receive to read")
            }
            Self::AlreadyReported { slot } => {
                write!(
                    f,
                    "receive slot {slot} was already reported; re-post it first"
                )
            }
            Self::CompletionNotObserved { slot } => write!(
                f,
                "receive slot {slot} completed but wait_recv was not called"
            ),
            Self::Protocol(message) => {
                write!(f, "NetworkDirect protocol violation: {message}")
            }
        }
    }
}

impl std::error::Error for EndpointError {}

// ---------------------------------------------------------------------------
// Endpoint state
// ---------------------------------------------------------------------------

#[derive(Clone, Copy)]
enum SendState {
    Idle,
    Posted,
    Done(ffi::HRESULT),
}

#[derive(Clone, Copy)]
enum RecvState {
    /// Available for its first Receive. Only the handshake slot is preposted.
    Unposted,
    Posted,
    Done {
        status: ffi::HRESULT,
        bytes: usize,
        reported: bool,
    },
}

struct SendSlot {
    state: SendState,
}

struct RecvSlot {
    state: RecvState,
}

/// A connected-or-connectable NDv2 Send/Receive endpoint.
///
/// The endpoint borrows the [`Adapter`] it was built from, so the adapter (and
/// therefore its device) outlives every interface created here. It never
/// releases the adapter itself.
pub struct NativeEndpoint<'a> {
    ov_file: ffi::HANDLE,
    event: ffi::HANDLE,
    ov: Box<ffi::OVERLAPPED>,

    cq: Option<NonNull<ffi::IND2CompletionQueue>>,
    mr: Option<NonNull<ffi::IND2MemoryRegion>>,
    qp: Option<NonNull<ffi::IND2QueuePair>>,
    connector: Option<NonNull<ffi::IND2Connector>>,
    listener: Option<NonNull<ffi::IND2Listener>>,

    mem: *mut u8,
    stride: usize,
    depth: usize,
    message_len: usize,
    local_token: u32,

    local: SocketAddrV4,
    peer: Option<SocketAddrV4>,
    role: Role,

    connected: bool,
    registered: bool,
    sends: Vec<SendSlot>,
    recvs: Vec<RecvSlot>,
    outstanding: usize,
    // GetResults writes up to RESULT_BATCH records synchronously. Reuse the
    // initialized array across polls, including polls that yield no results.
    results: [ffi::ND2_RESULT; RESULT_BATCH],
    poisoned: Option<String>,
    timeout: Duration,

    /// Ties the endpoint to the borrow of the adapter it was created from.
    /// Raw pointers already make this type `!Send`/`!Sync`.
    _borrow: PhantomData<&'a ()>,
}

// ---------------------------------------------------------------------------
// Construction
// ---------------------------------------------------------------------------

impl<'a> NativeEndpoint<'a> {
    /// Creates the completion queue, memory region, queue pair and connector,
    /// allocates and registers the slot region, and preposts the handshake receive.
    ///
    /// No connection exists yet; call [`Self::connect`] or [`Self::accept`]
    /// (or [`Self::start`], which dispatches on the role).
    pub fn new<'rt>(adapter: &'a Adapter<'rt>, cfg: NativeConfig) -> Result<Self, EndpointError> {
        let (stride, mem_len, cq_depth) = validate_config(&cfg)?;
        let info = adapter.info().map_err(EndpointError::Adapter)?;
        check_capabilities(&cfg, &info, mem_len, cq_depth)?;

        let adapter_ptr = adapter.raw();
        if adapter_ptr.is_null() {
            return Err(EndpointError::State("adapter returned a null interface"));
        }

        let depth = cfg.depth;
        let mut ep = NativeEndpoint {
            ov_file: ffi::INVALID_HANDLE_VALUE,
            event: ptr::null_mut(),
            ov: Box::new(unsafe { core::mem::zeroed::<ffi::OVERLAPPED>() }),
            cq: None,
            mr: None,
            qp: None,
            connector: None,
            listener: None,
            mem: ptr::null_mut(),
            stride,
            depth,
            message_len: cfg.message_len,
            local_token: 0,
            local: cfg.local,
            peer: cfg.peer,
            role: if cfg.peer.is_some() {
                Role::Client
            } else {
                Role::Listener
            },
            connected: false,
            registered: false,
            sends: (0..depth)
                .map(|_| SendSlot {
                    state: SendState::Idle,
                })
                .collect(),
            recvs: (0..depth)
                .map(|_| RecvSlot {
                    state: RecvState::Unposted,
                })
                .collect(),
            outstanding: 0,
            results: unsafe { core::mem::zeroed() },
            poisoned: None,
            timeout: cfg.timeout,
            _borrow: PhantomData,
        };

        ep.ov_file = unsafe { create_overlapped_file(adapter_ptr)? };

        let event = unsafe { ffi::CreateEventW(ptr::null(), ffi::FALSE, ffi::FALSE, ptr::null()) };
        if event.is_null() {
            return Err(win32_error("CreateEventW"));
        }
        ep.event = event;
        ep.ov.hEvent = event;

        let cq = unsafe { create_completion_queue(adapter_ptr, ep.ov_file, cq_depth)? };
        ep.cq = Some(cq);

        let mr = unsafe { create_memory_region(adapter_ptr, ep.ov_file)? };
        ep.mr = Some(mr);

        let mem = unsafe {
            ffi::VirtualAlloc(
                ptr::null_mut(),
                mem_len,
                ffi::MEM_RESERVE | ffi::MEM_COMMIT,
                ffi::PAGE_READWRITE,
            )
        };
        if mem.is_null() {
            return Err(win32_error("VirtualAlloc"));
        }
        ep.mem = mem as *mut u8;

        let ov = ep.ov_ptr();
        let hr = unsafe { memory_region_register(mr.as_ptr(), ep.mem, mem_len, ov) };
        ep.finish_overlapped("MemoryRegion::Register", mr.as_ptr() as *mut c_void, hr)?;
        ep.registered = true;
        ep.local_token = unsafe { memory_region_local_token(mr.as_ptr()) };

        let qp = unsafe {
            create_queue_pair(
                adapter_ptr,
                cq.as_ptr() as *mut c_void,
                CompletionKey::qp().as_context(),
                depth as u32,
            )?
        };
        ep.qp = Some(qp);

        if ep.role == Role::Listener {
            let listener = unsafe { create_listener(adapter_ptr, ep.ov_file)? };
            ep.listener = Some(listener);
        }

        let connector = unsafe { create_connector(adapter_ptr, ep.ov_file)? };
        ep.connector = Some(connector);

        // Both roles reserve slot zero for the opening control frame. The
        // receiver posts each subsequent window before advertising credit.
        unsafe {
            ep.post_recv_raw(0)?;
        }

        Ok(ep)
    }

    // -----------------------------------------------------------------------
    // Connection establishment
    // -----------------------------------------------------------------------

    /// Establishes the connection according to the configured role.
    pub fn start(&mut self) -> Result<(), EndpointError> {
        match self.role {
            Role::Client => self.connect(),
            Role::Listener => self.accept(),
        }
    }

    /// Connector path: bind `local`, `Connect`, and `CompleteConnect`.
    ///
    /// `Connect` requests zero inbound and zero outbound read limits.
    pub fn connect(&mut self) -> Result<(), EndpointError> {
        self.check_usable()?;
        if self.role != Role::Client {
            return Err(EndpointError::WrongRole { expected: "client" });
        }
        if self.connected {
            return Err(EndpointError::State("endpoint is already connected"));
        }

        let peer = self
            .peer
            .ok_or(EndpointError::State("client endpoint has no peer address"))?;
        let connector = self
            .connector
            .ok_or(EndpointError::State("connector is missing"))?;
        let qp = self
            .qp
            .ok_or(EndpointError::State("queue pair is missing"))?;

        let local = to_sockaddr_in(self.local);
        let remote = to_sockaddr_in(peer);

        // Bind is not an overlapped verb in the ND2 ABI: no OVERLAPPED is
        // passed, so ND_PENDING would itself be a contract violation.
        let hr = unsafe { connector_bind(connector.as_ptr(), &local) };
        strict_hr("Connector::Bind", hr)?;

        let ov = self.ov_ptr();
        let hr = unsafe { connector_connect(connector.as_ptr(), qp.as_ptr(), &remote, ov) };
        self.finish_overlapped("Connector::Connect", connector.as_ptr() as *mut c_void, hr)?;

        let ov = self.ov_ptr();
        let hr = unsafe { connector_complete_connect(connector.as_ptr(), ov) };
        self.finish_overlapped(
            "Connector::CompleteConnect",
            connector.as_ptr() as *mut c_void,
            hr,
        )?;

        self.connected = true;
        Ok(())
    }

    /// Listener path: bind `local`, `Listen`, `GetConnectionRequest`, `Accept`.
    ///
    /// The peer's private data is intentionally ignored; this endpoint needs
    /// no connection data beyond the socket addresses. `Accept` requests zero
    /// inbound and zero outbound read limits.
    pub fn accept(&mut self) -> Result<(), EndpointError> {
        self.check_usable()?;
        if self.role != Role::Listener {
            return Err(EndpointError::WrongRole {
                expected: "listener",
            });
        }
        if self.connected {
            return Err(EndpointError::State("endpoint is already connected"));
        }

        let listener = self
            .listener
            .ok_or(EndpointError::State("listener is missing"))?;
        let connector = self
            .connector
            .ok_or(EndpointError::State("connector is missing"))?;
        let qp = self
            .qp
            .ok_or(EndpointError::State("queue pair is missing"))?;

        let local = to_sockaddr_in(self.local);

        let hr = unsafe { listener_bind(listener.as_ptr(), &local) };
        strict_hr("Listener::Bind", hr)?;

        let hr = unsafe { listener_listen(listener.as_ptr(), 1) };
        strict_hr("Listener::Listen", hr)?;
        eprintln!("listening on {}", self.local);

        let ov = self.ov_ptr();
        let hr =
            unsafe { listener_get_connection_request(listener.as_ptr(), connector.as_ptr(), ov) };
        self.finish_overlapped(
            "Listener::GetConnectionRequest",
            listener.as_ptr() as *mut c_void,
            hr,
        )?;

        let ov = self.ov_ptr();
        let hr = unsafe { connector_accept(connector.as_ptr(), qp.as_ptr(), ov) };
        self.finish_overlapped("Connector::Accept", connector.as_ptr() as *mut c_void, hr)?;

        self.connected = true;
        Ok(())
    }

    /// Gracefully ends an established connection.
    ///
    /// All sent messages must already have been collected with
    /// [`Self::wait_send`]. The queue pair is flushed and every outstanding
    /// receive completion is drained before `Disconnect`, so no buffer is
    /// provider-owned when this returns. The peer observes a normal
    /// disconnect rather than a process that vanished mid-transfer.
    pub fn disconnect(&mut self) -> Result<(), EndpointError> {
        self.check_usable()?;
        if !self.connected {
            return Err(EndpointError::NotConnected);
        }
        for (slot, send) in self.sends.iter().enumerate() {
            if !matches!(send.state, SendState::Idle) {
                return Err(EndpointError::Slot {
                    slot,
                    state: "a send is still outstanding or its result is uncollected",
                });
            }
        }

        if self.outstanding > 0 {
            self.flush_and_drain()?;
        }

        let connector = self
            .connector
            .ok_or(EndpointError::State("connector is missing"))?;
        let ov = self.ov_ptr();
        let hr = unsafe { connector_disconnect(connector.as_ptr(), ov) };
        self.finish_overlapped(
            "Connector::Disconnect",
            connector.as_ptr() as *mut c_void,
            hr,
        )?;

        self.connected = false;
        Ok(())
    }

    // -----------------------------------------------------------------------
    // Two-sided data path
    // -----------------------------------------------------------------------

    /// Returns the mutable send buffer for `slot`.
    ///
    /// Fails unless the slot is idle: a buffer is immutable from
    /// [`Self::post_send`] until [`Self::wait_send`] has collected the
    /// completion.
    pub fn send_buf(&mut self, slot: usize) -> Result<&mut [u8], EndpointError> {
        self.check_usable()?;
        let slot = self.check_slot(slot)?;
        match self.sends[slot].state {
            SendState::Idle => {}
            SendState::Posted => {
                return Err(EndpointError::Slot {
                    slot,
                    state: "send buffer is immutable while a send is posted",
                })
            }
            SendState::Done(_) => {
                return Err(EndpointError::Slot {
                    slot,
                    state: "send completed but its result was not collected",
                })
            }
        }

        let len = self.message_len;
        let start = unsafe { self.mem.add(slot * self.stride) };
        Ok(unsafe { core::slice::from_raw_parts_mut(start, len) })
    }

    /// Sends the requested prefix of the registered slot.
    ///
    /// The send completion is collected with [`Self::wait_send`].
    pub fn post_send(&mut self, slot: usize, bytes: usize) -> Result<(), EndpointError> {
        self.check_usable()?;
        if !self.connected {
            return Err(EndpointError::NotConnected);
        }
        if bytes == 0 || bytes > self.message_len {
            return Err(EndpointError::Config {
                field: "send length",
                detail: format!("{bytes} exceeds slot bounds"),
            });
        }
        let slot = self.check_slot(slot)?;
        match self.sends[slot].state {
            SendState::Idle => unsafe { self.post_send_raw(slot, bytes) },
            SendState::Posted => Err(EndpointError::Slot {
                slot,
                state: "one send is already posted on this slot",
            }),
            SendState::Done(_) => Err(EndpointError::Slot {
                slot,
                state: "send result was not collected",
            }),
        }
    }

    /// Waits for the send on `slot` and returns its final status.
    ///
    /// Only `ND_SUCCESS` is accepted. `BytesTransferred` is deliberately not
    /// examined for sends.
    pub fn wait_send(&mut self, slot: usize) -> Result<(), EndpointError> {
        self.check_usable()?;
        if !self.connected {
            return Err(EndpointError::NotConnected);
        }
        let slot = self.check_slot(slot)?;

        match self.sends[slot].state {
            SendState::Idle => {
                return Err(EndpointError::Slot {
                    slot,
                    state: "no send is posted",
                })
            }
            SendState::Done(hr) => {
                self.sends[slot].state = SendState::Idle;
                return strict_hr("Send completion", hr);
            }
            SendState::Posted => {}
        }

        let start = unsafe { ffi::GetTickCount64() };
        let limit = self.timeout_millis() as u64;
        let mut spins = 0u32;
        loop {
            self.poll_once()?;
            match self.sends[slot].state {
                SendState::Done(hr) => {
                    self.sends[slot].state = SendState::Idle;
                    return strict_hr("Send completion", hr);
                }
                SendState::Posted => {}
                SendState::Idle => {
                    return Err(EndpointError::Protocol(
                        "send slot lost its posted state".into(),
                    ))
                }
            }
            if unsafe { ffi::GetTickCount64() }.saturating_sub(start) >= limit {
                return Err(EndpointError::Timeout {
                    op: "Send completion",
                    ms: limit,
                });
            }
            backoff(&mut spins);
        }
    }

    /// Reads the bytes of a completed receive on `slot`.
    ///
    /// The returned slice is exactly `BytesTransferred` long and remains valid
    /// until [`Self::post_recv`] arms the slot again; the borrow checker
    /// enforces that.
    pub fn recv_buf(&self, slot: usize) -> Result<&[u8], EndpointError> {
        self.check_usable()?;
        let slot = self.check_slot(slot)?;
        match self.recvs[slot].state {
            RecvState::Done {
                status: ffi::ND_SUCCESS,
                bytes,
                ..
            } => {
                let len = bytes.min(self.message_len);
                let start = unsafe { self.mem.add((self.depth + slot) * self.stride) };
                Ok(unsafe { core::slice::from_raw_parts(start as *const u8, len) })
            }
            RecvState::Done { status, .. } => Err(EndpointError::Hresult {
                op: "Receive",
                hr: status,
            }),
            RecvState::Posted => Err(EndpointError::ReceiveNotReady { slot }),
            RecvState::Unposted => Err(EndpointError::State("receive slot was never posted")),
        }
    }

    /// Re-arms the receive buffer for `slot`.
    ///
    /// The previous completion must have been collected with
    /// [`Self::wait_recv`] first; otherwise a completion (and its status) could
    /// be silently discarded.
    pub fn post_recv(&mut self, slot: usize) -> Result<(), EndpointError> {
        self.check_usable()?;
        if !self.connected {
            return Err(EndpointError::NotConnected);
        }
        let slot = self.check_slot(slot)?;
        match self.recvs[slot].state {
            RecvState::Unposted | RecvState::Done { reported: true, .. } => unsafe {
                self.post_recv_raw(slot)
            },
            RecvState::Done {
                reported: false, ..
            } => Err(EndpointError::CompletionNotObserved { slot }),
            RecvState::Posted => Err(EndpointError::Slot {
                slot,
                state: "one receive is already posted on this slot",
            }),
        }
    }

    /// Waits for the receive on `slot` and returns `BytesTransferred`.
    ///
    /// The completion stays readable through [`Self::recv_buf`] until the slot
    /// is re-posted. Calling this twice for one completion is rejected.
    pub fn wait_recv(&mut self, slot: usize) -> Result<usize, EndpointError> {
        self.check_usable()?;
        if !self.connected {
            return Err(EndpointError::NotConnected);
        }
        let slot = self.check_slot(slot)?;

        match self.recvs[slot].state {
            RecvState::Posted => {}
            RecvState::Done { reported: true, .. } => {
                return Err(EndpointError::AlreadyReported { slot })
            }
            RecvState::Done { .. } => return self.finish_recv_wait(slot),
            RecvState::Unposted => {
                return Err(EndpointError::State("receive slot was never posted"))
            }
        }

        let start = unsafe { ffi::GetTickCount64() };
        let limit = self.timeout_millis() as u64;
        let mut spins = 0u32;
        loop {
            self.poll_once()?;
            match self.recvs[slot].state {
                RecvState::Done { .. } => return self.finish_recv_wait(slot),
                RecvState::Posted => {}
                RecvState::Unposted => {
                    return Err(EndpointError::Protocol(
                        "receive slot lost its posted state".into(),
                    ))
                }
            }
            if unsafe { ffi::GetTickCount64() }.saturating_sub(start) >= limit {
                return Err(EndpointError::Timeout {
                    op: "Receive completion",
                    ms: limit,
                });
            }
            backoff(&mut spins);
        }
    }

    /// The endpoint's role.
    pub fn role(&self) -> Role {
        self.role
    }

    /// The configured number of send slots and, separately, receive slots.
    pub fn depth(&self) -> usize {
        self.depth
    }

    /// The exact message size, in bytes.
    pub fn message_len(&self) -> usize {
        self.message_len
    }

    // -----------------------------------------------------------------------
    // Completion routing
    // -----------------------------------------------------------------------

    /// Reaps one batch of completions and routes every one of them.
    fn poll_once(&mut self) -> Result<usize, EndpointError> {
        if let Some(message) = &self.poisoned {
            return Err(EndpointError::Protocol(message.clone()));
        }
        self.reap_batch().map_err(|e| self.poison(e.to_string()))
    }

    // GetResults removes the whole batch. Account for every identifiable
    // request even if an earlier CQE makes the connection unusable.
    fn reap_batch(&mut self) -> Result<usize, EndpointError> {
        let cq = match self.cq {
            Some(cq) => cq.as_ptr(),
            None => return Err(EndpointError::State("completion queue is missing")),
        };

        let got = unsafe {
            let vtbl = &*(*cq).lpVtbl;
            (vtbl.GetResults)(
                cq as *mut c_void,
                self.results.as_mut_ptr(),
                RESULT_BATCH as u32,
            )
        } as usize;

        if got > RESULT_BATCH {
            let message =
                format!("GetResults returned {got} results into a capacity of {RESULT_BATCH}");
            return Err(EndpointError::Protocol(message));
        }

        let mut first_error = None;
        for index in 0..got {
            let result = self.results[index];
            if let Err(error) = self.route(&result) {
                first_error.get_or_insert(error);
            }
        }

        first_error.map_or(Ok(got), Err)
    }

    /// Attributes one completion to its slot, rejecting anything that does not
    /// match exactly what was posted.
    fn route(&mut self, result: &ffi::ND2_RESULT) -> Result<(), EndpointError> {
        let qp_context = CompletionKey::raw(result.QueuePairContext);
        if qp_context != CompletionKey::qp().0 {
            return Err(EndpointError::Protocol(format!(
                "completion arrived for queue-pair context 0x{qp_context:016X}, \
                 not this endpoint's"
            )));
        }

        if result.Status == ffi::ND_PENDING {
            return Err(EndpointError::Protocol(
                "a completion carried ND_PENDING, which is not a final status".into(),
            ));
        }

        let (direction, slot) = CompletionKey::decode(result.RequestContext).ok_or_else(|| {
            EndpointError::Protocol(format!(
                "completion carried an unrecognized request context 0x{:016X}",
                CompletionKey::raw(result.RequestContext)
            ))
        })?;

        if slot >= self.depth {
            return Err(EndpointError::Protocol(format!(
                "completion referenced slot {slot}, outside 0..{}",
                self.depth
            )));
        }

        match direction {
            Direction::Send => {
                if result.RequestType != ffi::ND2_REQUEST_TYPE::Nd2RequestTypeSend {
                    return Err(EndpointError::Protocol(format!(
                        "send slot {slot} completed with request type {}, not Send",
                        result.RequestType.0
                    )));
                }
                match self.sends[slot].state {
                    SendState::Posted => {
                        self.sends[slot].state = SendState::Done(result.Status);
                        self.outstanding = self.outstanding.checked_sub(1).ok_or_else(|| {
                            EndpointError::Protocol(
                                "send completion without a posted request".into(),
                            )
                        })?;
                        Ok(())
                    }
                    SendState::Idle | SendState::Done(_) => Err(EndpointError::Protocol(format!(
                        "duplicate or unexpected completion for send slot {slot}"
                    ))),
                }
            }
            Direction::Recv => {
                if result.RequestType != ffi::ND2_REQUEST_TYPE::Nd2RequestTypeReceive {
                    return Err(EndpointError::Protocol(format!(
                        "receive slot {slot} completed with request type {}, not Receive",
                        result.RequestType.0
                    )));
                }
                match self.recvs[slot].state {
                    RecvState::Posted => {
                        let next = if result.Status == ffi::ND_SUCCESS {
                            // BytesTransferred is only meaningful for a
                            // successful receive, and it must fit the SGE.
                            let bytes = result.BytesTransferred as usize;
                            if bytes > self.message_len {
                                return Err(EndpointError::Protocol(format!(
                                    "receive slot {slot} reported {bytes} bytes for a \
                                     {} byte buffer",
                                    self.message_len
                                )));
                            }
                            RecvState::Done {
                                status: ffi::ND_SUCCESS,
                                bytes,
                                reported: false,
                            }
                        } else {
                            RecvState::Done {
                                status: result.Status,
                                bytes: 0,
                                reported: false,
                            }
                        };
                        self.recvs[slot].state = next;
                        self.outstanding = self.outstanding.checked_sub(1).ok_or_else(|| {
                            EndpointError::Protocol(
                                "receive completion without a posted request".into(),
                            )
                        })?;
                        Ok(())
                    }
                    RecvState::Done { .. } | RecvState::Unposted => Err(EndpointError::Protocol(
                        format!("duplicate or unexpected completion for receive slot {slot}"),
                    )),
                }
            }
        }
    }

    fn finish_recv_wait(&mut self, slot: usize) -> Result<usize, EndpointError> {
        match self.recvs[slot].state {
            RecvState::Done { status, bytes, .. } => {
                self.recvs[slot].state = RecvState::Done {
                    status,
                    bytes,
                    reported: true,
                };
                if status == ffi::ND_SUCCESS {
                    Ok(bytes)
                } else {
                    Err(EndpointError::Hresult {
                        op: "Receive",
                        hr: status,
                    })
                }
            }
            _ => Err(EndpointError::Protocol(
                "receive completion disappeared while reporting it".into(),
            )),
        }
    }

    fn poison(&mut self, message: String) -> EndpointError {
        if self.poisoned.is_none() {
            self.poisoned = Some(message.clone());
        }
        EndpointError::Protocol(message)
    }

    // -----------------------------------------------------------------------
    // Raw posting helpers
    // -----------------------------------------------------------------------

    unsafe fn post_send_raw(&mut self, slot: usize, bytes: usize) -> Result<(), EndpointError> {
        let qp = match self.qp {
            Some(qp) => qp,
            None => return Err(EndpointError::State("queue pair is missing")),
        };
        let sge = ffi::ND2_SGE {
            Buffer: self.mem.add(slot * self.stride) as *mut c_void,
            BufferLength: bytes as u32,
            MemoryRegionToken: self.local_token,
        };
        let hr = queue_pair_send(
            qp.as_ptr(),
            CompletionKey::send(slot).as_context(),
            &sge,
            1,
            0,
        );
        strict_hr("QueuePair::Send", hr)?;
        self.sends[slot].state = SendState::Posted;
        self.outstanding = self
            .outstanding
            .checked_add(1)
            .ok_or_else(|| EndpointError::Protocol("request counter overflow".into()))?;
        Ok(())
    }

    unsafe fn post_recv_raw(&mut self, slot: usize) -> Result<(), EndpointError> {
        let qp = match self.qp {
            Some(qp) => qp,
            None => return Err(EndpointError::State("queue pair is missing")),
        };
        let sge = ffi::ND2_SGE {
            Buffer: self.mem.add((self.depth + slot) * self.stride) as *mut c_void,
            BufferLength: self.message_len as u32,
            MemoryRegionToken: self.local_token,
        };
        let hr = queue_pair_receive(qp.as_ptr(), CompletionKey::recv(slot).as_context(), &sge, 1);
        strict_hr("QueuePair::Receive", hr)?;
        self.recvs[slot].state = RecvState::Posted;
        self.outstanding = self
            .outstanding
            .checked_add(1)
            .ok_or_else(|| EndpointError::Protocol("request counter overflow".into()))?;
        Ok(())
    }

    /// Flushes the queue pair and waits for every posted request to complete.
    fn flush_and_drain(&mut self) -> Result<(), EndpointError> {
        let qp = match self.qp {
            Some(qp) => qp,
            None => return Err(EndpointError::State("queue pair is missing")),
        };
        let hr = unsafe { queue_pair_flush(qp.as_ptr()) };
        strict_hr("QueuePair::Flush", hr)?;
        if !self.drain_until_zero() {
            fail_stop("queue pair flush did not complete every posted request");
        }
        Ok(())
    }

    /// Reclaims each posted slot by its own CQE, including cancelled operations.
    /// Freeing a registered buffer requires a final status for every request.
    fn drain_until_zero(&mut self) -> bool {
        let start = unsafe { ffi::GetTickCount64() };
        let mut last_progress = start;

        while self.outstanding > 0 {
            let got = match self.reap_batch() {
                Ok(count) => count,
                Err(error) => {
                    eprintln!("nd-transport: completion while draining: {error}");
                    return false;
                }
            };

            if got > 0 {
                last_progress = unsafe { ffi::GetTickCount64() };
            }

            let now = unsafe { ffi::GetTickCount64() };
            if now.saturating_sub(last_progress) >= DRAIN_IDLE_MS {
                return false;
            }
            if now.saturating_sub(start) >= DRAIN_TOTAL_MS {
                return false;
            }

            if got == 0 {
                unsafe { ffi::Sleep(1) };
            } else {
                unsafe { ffi::SwitchToThread() };
            }
        }
        true
    }

    // -----------------------------------------------------------------------
    // Overlapped verb support
    // -----------------------------------------------------------------------

    /// Prepares the single reusable `OVERLAPPED` and its event.
    fn ov_ptr(&mut self) -> *mut ffi::OVERLAPPED {
        unsafe {
            ffi::ResetEvent(self.event);
            let overlapped = &mut *self.ov;
            overlapped.Internal = 0;
            overlapped.InternalHigh = 0;
            overlapped.Anonymous.Pointer = ptr::null_mut();
            overlapped.hEvent = self.event;
            overlapped as *mut ffi::OVERLAPPED
        }
    }

    /// Waits for an overlapped verb. `ND_SUCCESS` and `ND_PENDING` are the only
    /// acceptable immediate results; a pending verb is bounded by the
    /// configured timeout and cancelled/drained if it expires.
    fn finish_overlapped(
        &mut self,
        op: &'static str,
        object: *mut c_void,
        hr: ffi::HRESULT,
    ) -> Result<(), EndpointError> {
        if hr == ffi::ND_SUCCESS {
            return Ok(());
        }
        if hr != ffi::ND_PENDING {
            return Err(EndpointError::Hresult { op, hr });
        }

        let waited = unsafe { ffi::WaitForSingleObject(self.event, self.timeout_millis()) };
        if waited == ffi::WAIT_OBJECT_0 {
            let final_hr = self.poll_final(op, object);
            return strict_hr(op, final_hr);
        }

        // Either the deadline expired or the wait itself failed. Cancel and
        // wait for the provider to hand the OVERLAPPED back before returning.
        // Cancellation is advisory. GetOverlappedResult returns ownership.
        unsafe { cancel_overlapped_requests(object) };
        let final_hr = self.poll_final(op, object);
        if final_hr == ffi::ND_SUCCESS {
            return Ok(());
        }

        if waited == ffi::WAIT_TIMEOUT {
            Err(EndpointError::Timeout {
                op,
                ms: self.timeout_millis() as u64,
            })
        } else {
            Err(EndpointError::Canceled { op })
        }
    }

    /// Polls `GetOverlappedResult` until the provider finalizes the verb. If
    /// the provider never does, the OVERLAPPED (and any posted buffer) is still
    /// provider-owned; there is no safe continuation.
    fn poll_final(&mut self, op: &'static str, object: *mut c_void) -> ffi::HRESULT {
        let start = unsafe { ffi::GetTickCount64() };
        loop {
            let hr =
                unsafe { get_overlapped_result(object, &mut *self.ov as *mut ffi::OVERLAPPED) };
            if hr != ffi::ND_PENDING {
                return hr;
            }
            if unsafe { ffi::GetTickCount64() }.saturating_sub(start) >= CANCEL_GRACE_MS {
                let message = format!(
                    "{op}: provider never finalized its OVERLAPPED after cancellation \
                     ({CANCEL_GRACE_MS} ms)"
                );
                fail_stop(&message);
            }
            unsafe { ffi::Sleep(1) };
        }
    }

    // -----------------------------------------------------------------------
    // Small checks
    // -----------------------------------------------------------------------

    fn check_usable(&self) -> Result<(), EndpointError> {
        match &self.poisoned {
            Some(message) => Err(EndpointError::Protocol(message.clone())),
            None => Ok(()),
        }
    }

    fn check_slot(&self, slot: usize) -> Result<usize, EndpointError> {
        if slot >= self.depth {
            Err(EndpointError::SlotOutOfRange {
                slot,
                depth: self.depth,
            })
        } else {
            Ok(slot)
        }
    }

    fn timeout_millis(&self) -> u32 {
        let millis = self.timeout.as_millis();
        if millis == 0 {
            1
        } else if millis > u32::MAX as u128 {
            u32::MAX
        } else {
            millis as u32
        }
    }
}

// ---------------------------------------------------------------------------
// Teardown
// ---------------------------------------------------------------------------

impl crate::bench::Port for NativeEndpoint<'_> {
    fn send_buf(&mut self, slot: usize) -> Result<&mut [u8], String> {
        NativeEndpoint::send_buf(self, slot).map_err(|e| e.to_string())
    }
    fn recv_buf(&self, slot: usize) -> Result<&[u8], String> {
        NativeEndpoint::recv_buf(self, slot).map_err(|e| e.to_string())
    }
    fn post_recv(&mut self, slot: usize) -> Result<(), String> {
        NativeEndpoint::post_recv(self, slot).map_err(|e| e.to_string())
    }
    fn post_send(&mut self, slot: usize, bytes: usize) -> Result<(), String> {
        NativeEndpoint::post_send(self, slot, bytes).map_err(|e| e.to_string())
    }
    fn wait_send(&mut self, slot: usize) -> Result<(), String> {
        NativeEndpoint::wait_send(self, slot).map_err(|e| e.to_string())
    }
    fn wait_recv(&mut self, slot: usize) -> Result<(), String> {
        NativeEndpoint::wait_recv(self, slot)
            .map(|_| ())
            .map_err(|e| e.to_string())
    }
}

impl<'a> Drop for NativeEndpoint<'a> {
    fn drop(&mut self) {
        unsafe { self.teardown() }
    }
}

impl<'a> NativeEndpoint<'a> {
    /// Flush, drain, disconnect, deregister, release. Any step whose safety
    /// cannot be confirmed fails the process rather than freeing memory the
    /// adapter may still touch.
    unsafe fn teardown(&mut self) {
        if self.event.is_null() {
            // Construction failed before the event existed, so no overlapped
            // verb and no posted request can exist either.
            if self.registered || self.outstanding > 0 {
                fail_stop("endpoint has provider-owned resources but no event handle");
            }
        } else {
            if self.outstanding > 0 {
                if let Some(qp) = self.qp {
                    let hr = queue_pair_flush(qp.as_ptr());
                    if hr != ffi::ND_SUCCESS {
                        eprintln!(
                            "nd-transport: QueuePair::Flush during teardown returned 0x{:08X}",
                            hr as u32
                        );
                    }
                }
                if !self.drain_until_zero() {
                    fail_stop("a posted request never completed after Flush");
                }
            }

            if self.connected {
                self.connected = false;
                if let Some(connector) = self.connector {
                    let ov = self.ov_ptr();
                    let hr = connector_disconnect(connector.as_ptr(), ov);
                    match self.finish_overlapped(
                        "Connector::Disconnect",
                        connector.as_ptr() as *mut c_void,
                        hr,
                    ) {
                        Ok(()) => {}
                        Err(error) => {
                            // Nothing else can safely be done; the connection
                            // is already quiesced and the peer will see the
                            // transport go away.
                            eprintln!("nd-transport: disconnect during teardown failed: {error}");
                        }
                    }
                }
            }

            if self.registered {
                if let Some(mr) = self.mr {
                    let ov = self.ov_ptr();
                    let hr = memory_region_deregister(mr.as_ptr(), ov);
                    match self.finish_overlapped(
                        "MemoryRegion::Deregister",
                        mr.as_ptr() as *mut c_void,
                        hr,
                    ) {
                        Ok(()) => self.registered = false,
                        Err(_) => fail_stop(
                            "memory region deregistration could not be confirmed; \
                             freeing the slot region would be unsafe",
                        ),
                    }
                } else {
                    fail_stop("memory region is registered but missing");
                }
            }
        }

        // Dependencies: listener and connector first, then the queue pair that
        // references the completion queue, then the CQ, then the MR.
        if let Some(listener) = self.listener.take() {
            release_interface(listener.as_ptr() as *mut c_void);
        }
        if let Some(connector) = self.connector.take() {
            release_interface(connector.as_ptr() as *mut c_void);
        }
        if let Some(qp) = self.qp.take() {
            release_interface(qp.as_ptr() as *mut c_void);
        }
        if let Some(cq) = self.cq.take() {
            release_interface(cq.as_ptr() as *mut c_void);
        }
        if let Some(mr) = self.mr.take() {
            release_interface(mr.as_ptr() as *mut c_void);
        }

        if self.ov_file != ffi::INVALID_HANDLE_VALUE && !self.ov_file.is_null() {
            ffi::CloseHandle(self.ov_file);
            self.ov_file = ffi::INVALID_HANDLE_VALUE;
        }
        if !self.event.is_null() {
            ffi::CloseHandle(self.event);
            self.event = ptr::null_mut();
        }
        if !self.mem.is_null() {
            let freed = ffi::VirtualFree(self.mem as *mut c_void, 0, ffi::MEM_RELEASE);
            if freed == 0 {
                eprintln!(
                    "nd-transport: VirtualFree failed with Win32 error {}; leaking the region",
                    ffi::GetLastError()
                );
            }
            self.mem = ptr::null_mut();
        }
    }
}

// ---------------------------------------------------------------------------
// Configuration validation
// ---------------------------------------------------------------------------

fn validate_config(cfg: &NativeConfig) -> Result<(usize, usize, u32), EndpointError> {
    if cfg.depth == 0 || cfg.depth > MAX_DEPTH {
        return Err(EndpointError::Config {
            field: "depth",
            detail: format!("must be 1..={MAX_DEPTH}"),
        });
    }
    if cfg.message_len == 0 || cfg.message_len > MAX_MESSAGE_LEN {
        return Err(EndpointError::Config {
            field: "message_len",
            detail: format!("must be 1..={MAX_MESSAGE_LEN}"),
        });
    }
    if cfg.timeout.is_zero() {
        return Err(EndpointError::Config {
            field: "timeout",
            detail: "must be non-zero".into(),
        });
    }
    if cfg.peer.is_none() && cfg.local.port() == 0 {
        return Err(EndpointError::Config {
            field: "local",
            detail: "port must be non-zero".into(),
        });
    }
    if let Some(peer) = cfg.peer {
        if peer.port() == 0 {
            return Err(EndpointError::Config {
                field: "peer",
                detail: "port must be non-zero".into(),
            });
        }
    }

    let stride = align_up(cfg.message_len, SLOT_ALIGN).ok_or_else(|| EndpointError::Config {
        field: "message_len",
        detail: "slot alignment overflow".into(),
    })?;
    let mem_len = stride
        .checked_mul(cfg.depth * 2)
        .ok_or_else(|| EndpointError::Config {
            field: "message_len",
            detail: "slot region size overflow".into(),
        })?;
    let cq_depth = (cfg.depth * 2).next_power_of_two();
    if cq_depth > u32::MAX as usize {
        return Err(EndpointError::Config {
            field: "depth",
            detail: "completion queue depth overflow".into(),
        });
    }

    Ok((stride, mem_len, cq_depth as u32))
}

fn check_capabilities(
    cfg: &NativeConfig,
    info: &ffi::ND2_ADAPTER_INFO,
    mem_len: usize,
    cq_depth: u32,
) -> Result<(), EndpointError> {
    let need = |what: &'static str, needed: u64, available: u64| -> Result<(), EndpointError> {
        if available < needed {
            Err(EndpointError::Capability {
                what,
                needed,
                available,
            })
        } else {
            Ok(())
        }
    };

    need(
        "MaxTransferLength",
        cfg.message_len as u64,
        info.MaxTransferLength as u64,
    )?;
    need("MaxReceiveSge", 1, info.MaxReceiveSge as u64)?;
    need("MaxInitiatorSge", 1, info.MaxInitiatorSge as u64)?;
    need(
        "MaxReceiveQueueDepth",
        cfg.depth as u64,
        info.MaxReceiveQueueDepth as u64,
    )?;
    need(
        "MaxInitiatorQueueDepth",
        cfg.depth as u64,
        info.MaxInitiatorQueueDepth as u64,
    )?;
    need(
        "MaxCompletionQueueDepth",
        cq_depth as u64,
        info.MaxCompletionQueueDepth as u64,
    )?;
    need(
        "MaxRegistrationSize",
        mem_len as u64,
        info.MaxRegistrationSize as u64,
    )?;

    // Connect/Accept request zero read limits, so no read-limit capability is
    // needed. This endpoint never posts Read, Write, Bind or Invalidate.
    Ok(())
}

fn align_up(value: usize, align: usize) -> Option<usize> {
    debug_assert!(align.is_power_of_two());
    let mask = align - 1;
    value.checked_add(mask).map(|v| v & !mask)
}

// ---------------------------------------------------------------------------
// Small safe helpers
// ---------------------------------------------------------------------------

fn strict_hr(op: &'static str, hr: ffi::HRESULT) -> Result<(), EndpointError> {
    if hr == ffi::ND_SUCCESS {
        Ok(())
    } else {
        Err(EndpointError::Hresult { op, hr })
    }
}

fn win32_error(op: &'static str) -> EndpointError {
    EndpointError::Win32 {
        op,
        code: unsafe { ffi::GetLastError() },
    }
}

fn fail_stop(message: &str) -> ! {
    eprintln!("nd-transport native endpoint fail-stop: {message}");
    std::process::exit(3)
}

fn backoff(spins: &mut u32) {
    std::hint::spin_loop();
    *spins = spins.wrapping_add(1);
    if (*spins).is_multiple_of(1024) {
        std::thread::yield_now();
    }
}

fn to_sockaddr_in(addr: SocketAddrV4) -> ffi::sockaddr_in {
    ffi::sockaddr_in {
        sin_family: ffi::AF_INET as ffi::ADDRESS_FAMILY,
        // sin_port is stored in network byte order.
        sin_port: addr.port().to_be(),
        // S_addr must have the address octets in memory order. On the x64
        // little-endian target this is the native byte interpretation.
        sin_addr: ffi::IN_ADDR {
            S_addr: u32::from_ne_bytes(addr.ip().octets()),
        },
        sin_zero: [0; 8],
    }
}

// ---------------------------------------------------------------------------
// Raw FFI helpers
//
// Every unsafe call into the NDv2 ABI lives here or in a narrowly scoped
// `unsafe` block. The wrappers take object pointers explicitly and return the
// provider's HRESULT unmodified.
// ---------------------------------------------------------------------------

unsafe fn release_interface(object: *mut c_void) {
    if object.is_null() {
        return;
    }
    let vtbl = *(object as *mut *const ffi::IUnknownVtbl);
    ((*vtbl).Release)(object);
}

unsafe fn get_overlapped_result(object: *mut c_void, ov: *mut ffi::OVERLAPPED) -> ffi::HRESULT {
    let vtbl = *(object as *mut *const ffi::IND2OverlappedVtbl);
    ((*vtbl).GetOverlappedResult)(object, ov, ffi::FALSE)
}

unsafe fn cancel_overlapped_requests(object: *mut c_void) -> ffi::HRESULT {
    let vtbl = *(object as *mut *const ffi::IND2OverlappedVtbl);
    ((*vtbl).CancelOverlappedRequests)(object)
}

unsafe fn create_overlapped_file(
    adapter: *mut ffi::IND2Adapter,
) -> Result<ffi::HANDLE, EndpointError> {
    let vtbl = &*(*adapter).lpVtbl;
    let mut handle: ffi::HANDLE = ptr::null_mut();
    let hr = (vtbl.CreateOverlappedFile)(adapter as *mut c_void, &mut handle);
    if hr != ffi::ND_SUCCESS {
        return Err(EndpointError::Hresult {
            op: "Adapter::CreateOverlappedFile",
            hr,
        });
    }
    if handle.is_null() || handle == ffi::INVALID_HANDLE_VALUE {
        return Err(EndpointError::Protocol(
            "CreateOverlappedFile returned no handle".into(),
        ));
    }
    Ok(handle)
}

unsafe fn create_completion_queue(
    adapter: *mut ffi::IND2Adapter,
    ov_file: ffi::HANDLE,
    depth: u32,
) -> Result<NonNull<ffi::IND2CompletionQueue>, EndpointError> {
    let iid = ffi::IID_IND2CompletionQueue;
    let vtbl = &*(*adapter).lpVtbl;
    let mut raw: ffi::LPVOID = ptr::null_mut();
    let hr =
        (vtbl.CreateCompletionQueue)(adapter as *mut c_void, &iid, ov_file, depth, 0, 0, &mut raw);
    if hr != ffi::ND_SUCCESS {
        return Err(EndpointError::Hresult {
            op: "Adapter::CreateCompletionQueue",
            hr,
        });
    }
    NonNull::new(raw as *mut ffi::IND2CompletionQueue).ok_or_else(|| {
        EndpointError::Protocol("CreateCompletionQueue returned a null interface".into())
    })
}

unsafe fn create_memory_region(
    adapter: *mut ffi::IND2Adapter,
    ov_file: ffi::HANDLE,
) -> Result<NonNull<ffi::IND2MemoryRegion>, EndpointError> {
    let iid = ffi::IID_IND2MemoryRegion;
    let vtbl = &*(*adapter).lpVtbl;
    let mut raw: ffi::LPVOID = ptr::null_mut();
    let hr = (vtbl.CreateMemoryRegion)(adapter as *mut c_void, &iid, ov_file, &mut raw);
    if hr != ffi::ND_SUCCESS {
        return Err(EndpointError::Hresult {
            op: "Adapter::CreateMemoryRegion",
            hr,
        });
    }
    NonNull::new(raw as *mut ffi::IND2MemoryRegion).ok_or_else(|| {
        EndpointError::Protocol("CreateMemoryRegion returned a null interface".into())
    })
}

unsafe fn create_queue_pair(
    adapter: *mut ffi::IND2Adapter,
    completion_queue: *mut c_void,
    context: *mut c_void,
    depth: u32,
) -> Result<NonNull<ffi::IND2QueuePair>, EndpointError> {
    let iid = ffi::IID_IND2QueuePair;
    let vtbl = &*(*adapter).lpVtbl;
    let mut raw: ffi::LPVOID = ptr::null_mut();
    let hr = (vtbl.CreateQueuePair)(
        adapter as *mut c_void,
        &iid,
        completion_queue,
        completion_queue,
        context,
        depth,
        depth,
        1,
        1,
        0,
        &mut raw,
    );
    if hr != ffi::ND_SUCCESS {
        return Err(EndpointError::Hresult {
            op: "Adapter::CreateQueuePair",
            hr,
        });
    }
    NonNull::new(raw as *mut ffi::IND2QueuePair)
        .ok_or_else(|| EndpointError::Protocol("CreateQueuePair returned a null interface".into()))
}

unsafe fn create_connector(
    adapter: *mut ffi::IND2Adapter,
    ov_file: ffi::HANDLE,
) -> Result<NonNull<ffi::IND2Connector>, EndpointError> {
    let iid = ffi::IID_IND2Connector;
    let vtbl = &*(*adapter).lpVtbl;
    let mut raw: ffi::LPVOID = ptr::null_mut();
    let hr = (vtbl.CreateConnector)(adapter as *mut c_void, &iid, ov_file, &mut raw);
    if hr != ffi::ND_SUCCESS {
        return Err(EndpointError::Hresult {
            op: "Adapter::CreateConnector",
            hr,
        });
    }
    NonNull::new(raw as *mut ffi::IND2Connector)
        .ok_or_else(|| EndpointError::Protocol("CreateConnector returned a null interface".into()))
}

unsafe fn create_listener(
    adapter: *mut ffi::IND2Adapter,
    ov_file: ffi::HANDLE,
) -> Result<NonNull<ffi::IND2Listener>, EndpointError> {
    let iid = ffi::IID_IND2Listener;
    let vtbl = &*(*adapter).lpVtbl;
    let mut raw: ffi::LPVOID = ptr::null_mut();
    let hr = (vtbl.CreateListener)(adapter as *mut c_void, &iid, ov_file, &mut raw);
    if hr != ffi::ND_SUCCESS {
        return Err(EndpointError::Hresult {
            op: "Adapter::CreateListener",
            hr,
        });
    }
    NonNull::new(raw as *mut ffi::IND2Listener)
        .ok_or_else(|| EndpointError::Protocol("CreateListener returned a null interface".into()))
}

unsafe fn memory_region_register(
    mr: *mut ffi::IND2MemoryRegion,
    buffer: *mut u8,
    len: usize,
    ov: *mut ffi::OVERLAPPED,
) -> ffi::HRESULT {
    let vtbl = &*(*mr).lpVtbl;
    (vtbl.Register)(
        mr as *mut c_void,
        buffer as *const c_void,
        len,
        ffi::ND_MR_FLAG_ALLOW_LOCAL_WRITE,
        ov,
    )
}

unsafe fn memory_region_deregister(
    mr: *mut ffi::IND2MemoryRegion,
    ov: *mut ffi::OVERLAPPED,
) -> ffi::HRESULT {
    let vtbl = &*(*mr).lpVtbl;
    (vtbl.Deregister)(mr as *mut c_void, ov)
}

unsafe fn memory_region_local_token(mr: *mut ffi::IND2MemoryRegion) -> u32 {
    let vtbl = &*(*mr).lpVtbl;
    (vtbl.GetLocalToken)(mr as *mut c_void)
}

unsafe fn queue_pair_flush(qp: *mut ffi::IND2QueuePair) -> ffi::HRESULT {
    let vtbl = &*(*qp).lpVtbl;
    (vtbl.Flush)(qp as *mut c_void)
}

unsafe fn queue_pair_send(
    qp: *mut ffi::IND2QueuePair,
    context: *mut c_void,
    sge: *const ffi::ND2_SGE,
    count: u32,
    flags: u32,
) -> ffi::HRESULT {
    let vtbl = &*(*qp).lpVtbl;
    (vtbl.Send)(qp as *mut c_void, context, sge, count, flags)
}

unsafe fn queue_pair_receive(
    qp: *mut ffi::IND2QueuePair,
    context: *mut c_void,
    sge: *const ffi::ND2_SGE,
    count: u32,
) -> ffi::HRESULT {
    let vtbl = &*(*qp).lpVtbl;
    (vtbl.Receive)(qp as *mut c_void, context, sge, count)
}

unsafe fn connector_bind(
    connector: *mut ffi::IND2Connector,
    address: &ffi::sockaddr_in,
) -> ffi::HRESULT {
    let vtbl = &*(*connector).lpVtbl;
    (vtbl.Bind)(
        connector as *mut c_void,
        address as *const ffi::sockaddr_in as *const ffi::SOCKADDR,
        core::mem::size_of::<ffi::sockaddr_in>() as u32,
    )
}

unsafe fn connector_connect(
    connector: *mut ffi::IND2Connector,
    qp: *mut ffi::IND2QueuePair,
    remote: &ffi::sockaddr_in,
    ov: *mut ffi::OVERLAPPED,
) -> ffi::HRESULT {
    let vtbl = &*(*connector).lpVtbl;
    (vtbl.Connect)(
        connector as *mut c_void,
        qp as *mut c_void,
        remote as *const ffi::sockaddr_in as *const ffi::SOCKADDR,
        core::mem::size_of::<ffi::sockaddr_in>() as u32,
        0,
        0,
        ptr::null(),
        0,
        ov,
    )
}

unsafe fn connector_complete_connect(
    connector: *mut ffi::IND2Connector,
    ov: *mut ffi::OVERLAPPED,
) -> ffi::HRESULT {
    let vtbl = &*(*connector).lpVtbl;
    (vtbl.CompleteConnect)(connector as *mut c_void, ov)
}

unsafe fn connector_accept(
    connector: *mut ffi::IND2Connector,
    qp: *mut ffi::IND2QueuePair,
    ov: *mut ffi::OVERLAPPED,
) -> ffi::HRESULT {
    let vtbl = &*(*connector).lpVtbl;
    (vtbl.Accept)(
        connector as *mut c_void,
        qp as *mut c_void,
        0,
        0,
        ptr::null(),
        0,
        ov,
    )
}

unsafe fn connector_disconnect(
    connector: *mut ffi::IND2Connector,
    ov: *mut ffi::OVERLAPPED,
) -> ffi::HRESULT {
    let vtbl = &*(*connector).lpVtbl;
    (vtbl.Disconnect)(connector as *mut c_void, ov)
}

unsafe fn listener_bind(
    listener: *mut ffi::IND2Listener,
    address: &ffi::sockaddr_in,
) -> ffi::HRESULT {
    let vtbl = &*(*listener).lpVtbl;
    (vtbl.Bind)(
        listener as *mut c_void,
        address as *const ffi::sockaddr_in as *const ffi::SOCKADDR,
        core::mem::size_of::<ffi::sockaddr_in>() as u32,
    )
}

unsafe fn listener_listen(listener: *mut ffi::IND2Listener, backlog: u32) -> ffi::HRESULT {
    let vtbl = &*(*listener).lpVtbl;
    (vtbl.Listen)(listener as *mut c_void, backlog)
}

unsafe fn listener_get_connection_request(
    listener: *mut ffi::IND2Listener,
    connector: *mut ffi::IND2Connector,
    ov: *mut ffi::OVERLAPPED,
) -> ffi::HRESULT {
    let vtbl = &*(*listener).lpVtbl;
    (vtbl.GetConnectionRequest)(listener as *mut c_void, connector as *mut c_void, ov)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::Ipv4Addr;

    fn config(bytes: usize, depth: usize) -> NativeConfig {
        NativeConfig {
            local: SocketAddrV4::new(Ipv4Addr::LOCALHOST, 57420),
            peer: None,
            message_len: bytes,
            depth,
            timeout: Duration::from_secs(1),
        }
    }

    #[test]
    fn short_messages_use_aligned_regions_and_power_of_two_cqs() {
        assert_eq!(validate_config(&config(97, 3)).unwrap(), (4096, 24576, 8));
        assert_eq!(
            validate_config(&config(4097, 63)).unwrap(),
            (8192, 1032192, 128)
        );
    }

    #[test]
    fn two_sided_endpoint_accepts_zero_read_credits_and_enforces_physical_limits() {
        let cfg = config(97, 3);
        let (_, registered, cq) = validate_config(&cfg).unwrap();
        // The SDK record contains integers only. Set the exact resources the
        // requested Send/Receive endpoint uses, leaving all read limits at zero.
        let mut info: ffi::ND2_ADAPTER_INFO = unsafe { core::mem::zeroed() };
        info.MaxTransferLength = 97;
        info.MaxInitiatorSge = 1;
        info.MaxReceiveSge = 1;
        info.MaxInitiatorQueueDepth = 3;
        info.MaxReceiveQueueDepth = 3;
        info.MaxCompletionQueueDepth = cq;
        info.MaxRegistrationSize = registered;
        assert!(check_capabilities(&cfg, &info, registered, cq).is_ok());
        info.MaxRegistrationSize -= 1;
        assert!(matches!(
            check_capabilities(&cfg, &info, registered, cq),
            Err(EndpointError::Capability {
                what: "MaxRegistrationSize",
                ..
            })
        ));
        info.MaxRegistrationSize = registered;
        info.MaxCompletionQueueDepth -= 1;
        assert!(matches!(
            check_capabilities(&cfg, &info, registered, cq),
            Err(EndpointError::Capability {
                what: "MaxCompletionQueueDepth",
                ..
            })
        ));
    }
}
