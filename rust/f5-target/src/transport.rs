// SPDX-License-Identifier: Apache-2.0
//! Loopback transport for the F5 `-simpeer` fixture.
//!
//! The CM hello is 32 bytes of RDMA private data in each direction.  After it,
//! each capsule is 64 bytes followed by the payload its keyed SGL declares at
//! bytes 32..35.  The fixture sends a zero address and key because only the
//! payload - not a peer virtual address - crosses the stream; this transport
//! substitutes its own buffer, exactly as f5_simpeer.h does.
//!
//! The fixture serves exactly one admin queue (qid 0) and one I/O queue (qid 1),
//! so the transport tracks one bounded pair of socket owners.  The pair shares
//! one controller state: whichever socket goes away tears both down, and every
//! command re-checks the generation it was admitted under.  A second admin or a
//! stale I/O connection is closed without touching the session being served.

use crate::namespace::Namespace;
use crate::protocol::{Controller, Direction, CRQ_SIZE, MAX_IO_QUEUES, MAX_XFER};
use std::io::{self, Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

/// How often a blocked read wakes so an idle network can be told apart from a
/// frame that stopped halfway through.
const READ_TICK: Duration = Duration::from_secs(1);
const WRITE_TIMEOUT: Duration = Duration::from_secs(10);
/// A frame that stops making progress for this long is broken; an idle network
/// (no bytes of a new frame yet) is not.
const FRAME_TIMEOUT: Duration = Duration::from_secs(10);
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);

/// One admin + one I/O socket plus a small allowance for handshakes in flight.
const MAX_WORKERS: usize = 8;

pub fn serve(port: u16, image: &Path) -> io::Result<()> {
    // Loopback only: the framing below is a private fixture protocol that must
    // never leave this machine.
    let listener = TcpListener::bind(("127.0.0.1", port))?;
    let namespace = Namespace::open(image)?;
    let shared = Arc::new(Shared::new(Controller::new(namespace)));
    let slots = Arc::new(Slots::default());

    println!(
        "Test provider listening on 127.0.0.1:{}, data file {}",
        port,
        image.display()
    );
    io::stdout().flush()?;

    for stream in listener.incoming() {
        let Ok(stream) = stream else {
            // A transient accept failure must not stop the listener.
            continue;
        };
        let Some(guard) = Slots::try_acquire(&slots) else {
            // Bounded workers: excess connections (and partial handshakes) are
            // refused instead of growing the thread count without limit.
            drop(stream);
            continue;
        };
        let shared = Arc::clone(&shared);
        thread::spawn(move || {
            let _guard = guard;
            let _ = serve_client(stream, shared);
        });
    }
    Ok(())
}

/// The controller state and the sockets that own it.  One instance per pair.
struct Session {
    controller: Controller,
    generation: u64,
    admin: Option<TcpStream>,
    io: Option<TcpStream>,
}

struct Shared {
    session: Mutex<Session>,
}

impl Shared {
    fn new(controller: Controller) -> Shared {
        Shared {
            session: Mutex::new(Session {
                controller,
                generation: 0,
                admin: None,
                io: None,
            }),
        }
    }

    /// Registers the one admin socket.  A second admin is refused without
    /// resetting or touching the session already being served.
    fn attach_admin(&self, stream: &TcpStream) -> io::Result<Option<u64>> {
        let mut session = self.session.lock().unwrap();
        if session.admin.is_some() {
            return Ok(None);
        }
        let clone = stream.try_clone()?;
        let stale_io = session.io.take();
        session.generation = session.generation.wrapping_add(1);
        session.controller.begin_admin_session();
        session.admin = Some(clone);
        let generation = session.generation;
        drop(session);
        if let Some(stale) = stale_io {
            let _ = stale.shutdown(Shutdown::Both);
        }
        Ok(Some(generation))
    }

    /// Registers the one I/O socket, but only for a live session whose admin
    /// has connected and granted a queue.
    fn attach_io(&self, stream: &TcpStream, cntlid: u16) -> io::Result<Option<u64>> {
        let mut session = self.session.lock().unwrap();
        if session.admin.is_none() || session.io.is_some() {
            return Ok(None);
        }
        if cntlid != session.controller.cntlid()
            || !session.controller.admin_ready()
            || session.controller.queues_granted() == 0
        {
            return Ok(None);
        }
        session.io = Some(stream.try_clone()?);
        Ok(Some(session.generation))
    }

    /// Ends the whole pair when either socket goes away.  Bumping the
    /// generation makes the surviving worker's next command a no-op even if it
    /// has not yet noticed the shutdown.
    fn teardown(&self, generation: u64) {
        let mut session = self.session.lock().unwrap();
        if session.generation != generation {
            return;
        }
        let admin = session.admin.take();
        let io = session.io.take();
        session.generation = session.generation.wrapping_add(1);
        session.controller.begin_admin_session();
        drop(session);
        if let Some(stream) = admin {
            let _ = stream.shutdown(Shutdown::Both);
        }
        if let Some(stream) = io {
            let _ = stream.shutdown(Shutdown::Both);
        }
    }
}

fn serve_client(mut stream: TcpStream, shared: Arc<Shared>) -> io::Result<()> {
    stream.set_nodelay(true)?;
    stream.set_read_timeout(Some(READ_TICK))?;
    stream.set_write_timeout(Some(WRITE_TIMEOUT))?;

    // CM hello: recfmt/qid/host queue sizes/cntlid, 32 bytes.
    let mut hello = [0u8; 32];
    let deadline = Instant::now() + HANDSHAKE_TIMEOUT;
    if !read_exact(&mut stream, &mut hello, Some(deadline))? {
        return Ok(());
    }
    let recfmt = u16::from_le_bytes([hello[0], hello[1]]);
    let qid = u16::from_le_bytes([hello[2], hello[3]]);
    let hsqsize = u16::from_le_bytes([hello[6], hello[7]]);
    let cntlid = u16::from_le_bytes([hello[8], hello[9]]);
    if recfmt != 0 || qid > MAX_IO_QUEUES || (qid == 0 && u32::from(hsqsize) + 1 > 32) {
        return Ok(());
    }

    let generation = if qid == 0 {
        let Some(generation) = shared.attach_admin(&stream)? else {
            return Ok(());
        };
        generation
    } else {
        let Some(generation) = shared.attach_io(&stream, cntlid)? else {
            return Ok(());
        };
        generation
    };

    // The socket now owns a slot in the one session pair, so every exit path
    // tears the pair down.
    let result = run_session(&mut stream, &shared, qid, generation);
    shared.teardown(generation);
    result
}

fn run_session(
    stream: &mut TcpStream,
    shared: &Shared,
    qid: u16,
    generation: u64,
) -> io::Result<()> {
    // Accept private data: recfmt 0 and the controller's receive queue size.
    let mut accept = [0u8; 32];
    accept[2..4].copy_from_slice(&CRQ_SIZE.to_le_bytes());
    stream.write_all(&accept)?;

    let mut connect_deadline = Some(Instant::now() + HANDSHAKE_TIMEOUT);
    let mut capsule = [0u8; 64];
    loop {
        if !read_exact(stream, &mut capsule, connect_deadline)? {
            return Ok(());
        }
        // The fixture transport carries only keyed descriptors and only the
        // capsule's declared payload; peer addresses and keys stay local.
        if capsule[39] != 0x40
            || capsule[24..32].iter().any(|byte| *byte != 0)
            || capsule[35..39].iter().any(|byte| *byte != 0)
        {
            return Ok(());
        }
        let sgl_len = usize::from(capsule[32])
            | (usize::from(capsule[33]) << 8)
            | (usize::from(capsule[34]) << 16);
        if sgl_len > MAX_XFER {
            return Ok(());
        }

        let direction = {
            let session = shared.session.lock().unwrap();
            if session.generation != generation {
                return Ok(());
            }
            session.controller.direction(qid, &capsule)
        };
        if direction == Direction::None && sgl_len != 0 {
            return Ok(());
        }

        let mut payload = Vec::new();
        if direction == Direction::ToTarget {
            payload.resize(sgl_len, 0);
            let deadline = connect_deadline.unwrap_or_else(|| Instant::now() + FRAME_TIMEOUT);
            if !read_exact(stream, &mut payload, Some(deadline))? {
                return Ok(());
            }
        }

        let reply = {
            let mut session = shared.session.lock().unwrap();
            // Another worker may have ended the pair while the payload was
            // being read; this command must not act on the next session.
            if session.generation != generation {
                return Ok(());
            }
            session.controller.execute(qid, &capsule, sgl_len, &payload)
        };
        if reply.status.ok() && capsule[0] == 0x7f && capsule[4] == 1 {
            connect_deadline = None;
        }
        if reply.hold {
            continue;
        }

        let mut completion = [0u8; 16];
        completion[0..8].copy_from_slice(&reply.result.to_le_bytes());
        completion[12..14].copy_from_slice(&capsule[2..4]);
        completion[14..16].copy_from_slice(&reply.status.encode().to_le_bytes());
        stream.write_all(&completion)?;
        // A failed command has no data phase; a successful data-in command
        // returns exactly the SGL length the host offered.
        if reply.status.ok() && direction == Direction::ToHost {
            if reply.payload.len() != sgl_len {
                return Ok(());
            }
            stream.write_all(&reply.payload)?;
        }
    }
}

/// Reads a whole frame.  `Ok(false)` means the peer closed cleanly at a frame
/// boundary (or a handshake deadline expired while nothing had arrived).  A
/// timeout after part of a frame arrived is an error rather than an idle
/// network, so the 120 s KATO the fixture uses is not mistaken for a dead peer.
fn read_exact(
    stream: &mut TcpStream,
    buffer: &mut [u8],
    deadline: Option<Instant>,
) -> io::Result<bool> {
    let mut filled = 0;
    let mut last_progress = Instant::now();
    while filled < buffer.len() {
        // The deadline applies even to a peer that trickles bytes, so a partial
        // handshake cannot hold a worker slot forever.
        if deadline.is_some_and(|deadline| Instant::now() >= deadline) {
            return if filled == 0 {
                Ok(false)
            } else {
                Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "partial frame timed out",
                ))
            };
        }
        match stream.read(&mut buffer[filled..]) {
            Ok(0) => {
                if filled == 0 {
                    return Ok(false);
                }
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "peer closed inside a frame",
                ));
            }
            Ok(read) => {
                filled += read;
                last_progress = Instant::now();
            }
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                ) =>
            {
                if filled != 0 && last_progress.elapsed() >= FRAME_TIMEOUT {
                    return Err(io::Error::new(
                        io::ErrorKind::TimedOut,
                        "partial frame timed out",
                    ));
                }
            }
            Err(error) => return Err(error),
        }
    }
    Ok(true)
}

/// Bounds live worker threads, including connections still in their handshake.
#[derive(Default)]
struct Slots {
    active: AtomicUsize,
}

impl Slots {
    fn try_acquire(slots: &Arc<Slots>) -> Option<SlotGuard> {
        let mut active = slots.active.load(Ordering::Relaxed);
        loop {
            if active >= MAX_WORKERS {
                return None;
            }
            match slots.active.compare_exchange_weak(
                active,
                active + 1,
                Ordering::AcqRel,
                Ordering::Relaxed,
            ) {
                Ok(_) => {
                    return Some(SlotGuard {
                        slots: Arc::clone(slots),
                    })
                }
                Err(current) => active = current,
            }
        }
    }
}

struct SlotGuard {
    slots: Arc<Slots>,
}

impl Drop for SlotGuard {
    fn drop(&mut self) {
        self.slots.active.fetch_sub(1, Ordering::AcqRel);
    }
}
