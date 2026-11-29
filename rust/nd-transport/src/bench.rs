// SPDX-License-Identifier: Apache-2.0

//! One-directional send/receive benchmark over a caller-owned synchronous port.
//!
//! The caller connects and pre-posts receive slot 0 before setup; `run` posts the
//! rest. Buffers are exactly `Config::bytes` (64 B..=1 MiB, no page multiple);
//! the backend owns registration. Slots are reused for control frames between data windows.
//! Each frame carries a 32-byte little-endian header: kind, sequence, exact config.
//! Throughput returns one 64-byte credit per data window; the numerator counts data frames.
//! Latency uses depth 1 with a full-size reply and records per-message RTTs.
//! Throughput uses one timer for the measured interval. Both modes exclude
//! warmup and the finish handshake. The client owns the timing results.

use std::time::Instant;

pub const MIN_BYTES: usize = 64;
pub const MAX_BYTES: usize = 1 << 20;
pub const MAX_DEPTH: usize = 64;
pub const MAX_ITERATIONS: u32 = 1_000_000;
const HDR: usize = 32;

#[repr(u8)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mode {
    #[default]
    Latency,
    Throughput,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    Client,
    Server,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Config {
    pub mode: Mode,
    pub bytes: usize,
    pub depth: usize,
    pub iterations: u32,
    pub warmup: u32,
}

impl Config {
    pub fn validate(&self) -> Result<(), String> {
        if !(MIN_BYTES..=MAX_BYTES).contains(&self.bytes) {
            return Err(format!("bytes must be {MIN_BYTES}..={MAX_BYTES}"));
        }
        if !(1..=MAX_DEPTH).contains(&self.depth) {
            return Err(format!("depth must be 1..={MAX_DEPTH}"));
        }
        if self.mode == Mode::Latency && self.depth != 1 {
            return Err("latency requires depth 1".into());
        }
        if self.iterations == 0 || self.iterations > MAX_ITERATIONS {
            return Err(format!("iterations must be 1..={MAX_ITERATIONS}"));
        }
        if self.warmup > MAX_ITERATIONS {
            return Err(format!("warmup must be 0..={MAX_ITERATIONS}"));
        }
        self.warmup
            .checked_add(self.iterations)
            .map(|_| ())
            .ok_or_else(|| "warmup + iterations overflows u32".to_string())
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Summary {
    pub mode: Mode,
    pub bytes: usize,
    pub depth: usize,
    pub iterations: u32,
    pub payload_bytes: u64,
    pub elapsed_ns: u64,
    pub p50_ns: u64,
    pub p99_ns: u64,
}

pub trait Port {
    fn send_buf(&mut self, slot: usize) -> Result<&mut [u8], String>;
    fn recv_buf(&self, slot: usize) -> Result<&[u8], String>;
    fn post_recv(&mut self, slot: usize) -> Result<(), String>;
    fn post_send(&mut self, slot: usize, bytes: usize) -> Result<(), String>;
    fn wait_send(&mut self, slot: usize) -> Result<(), String>;
    fn wait_recv(&mut self, slot: usize) -> Result<(), String>;
}

#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Hello = 1,
    Ready,
    Data,
    Ack,
    Finish,
    FinishAck,
}

fn put_header(buf: &mut [u8], kind: Kind, seq: u32, cfg: &Config) {
    buf[0] = kind as u8;
    buf[1] = cfg.mode as u8;
    buf[2..4].copy_from_slice(b"N2");
    buf[4..8].copy_from_slice(&seq.to_le_bytes());
    buf[8..12].copy_from_slice(&cfg.iterations.to_le_bytes());
    buf[12..16].copy_from_slice(&cfg.warmup.to_le_bytes());
    buf[16..24].copy_from_slice(&(cfg.bytes as u64).to_le_bytes());
    buf[24..32].copy_from_slice(&(cfg.depth as u64).to_le_bytes());
}

fn frame_len(cfg: &Config, kind: Kind) -> usize {
    match kind {
        Kind::Data => cfg.bytes,
        Kind::Ack if cfg.mode == Mode::Latency => cfg.bytes,
        _ => MIN_BYTES,
    }
}

fn send_frame(
    io: &mut impl Port,
    slot: usize,
    cfg: &Config,
    kind: Kind,
    seq: u32,
) -> Result<(), String> {
    put_header(io.send_buf(slot)?, kind, seq, cfg);
    io.post_send(slot, frame_len(cfg, kind))
}

fn check_frame(
    buf: &[u8],
    cfg: &Config,
    kind: Kind,
    seq: u32,
    payload: Option<&[u8]>,
) -> Result<(), String> {
    let wanted = frame_len(cfg, kind);
    if buf.len() != wanted {
        return Err(format!("frame is {} bytes, want {wanted}", buf.len()));
    }
    let mut want = [0u8; HDR];
    put_header(&mut want, kind, seq, cfg);
    if buf[..HDR] != want[..] {
        return Err(format!("header mismatch for {kind:?} seq {seq}"));
    }
    if payload.is_some_and(|expected| &buf[HDR..] != expected) {
        return Err(format!("payload mismatch at seq {seq}"));
    }
    Ok(())
}

fn prepare(cfg: &Config, io: &mut impl Port) -> Result<Vec<Vec<u8>>, String> {
    let mut expected = Vec::with_capacity(cfg.depth);
    for slot in 0..cfg.depth {
        let mut payload = vec![0u8; cfg.bytes - HDR];
        for (i, byte) in payload.iter_mut().enumerate() {
            *byte = (slot as u8)
                .wrapping_mul(31)
                .wrapping_add((i as u8).wrapping_mul(13))
                .wrapping_add(7);
        }
        let buf = io.send_buf(slot)?;
        if buf.len() != cfg.bytes {
            return Err(format!(
                "send slot {slot} is {} bytes, want {}",
                buf.len(),
                cfg.bytes
            ));
        }
        buf[HDR..].copy_from_slice(&payload);
        expected.push(payload);
    }
    Ok(expected)
}

fn batch_len(cfg: &Config, seq: u32) -> u32 {
    let end = if seq < cfg.warmup {
        cfg.warmup
    } else {
        cfg.warmup + cfg.iterations
    };
    (end - seq).min(cfg.depth as u32)
}

fn percentile(sorted: &[u64], p: u32) -> u64 {
    if sorted.is_empty() {
        return 0;
    }
    let rank = (p as u64 * sorted.len() as u64).div_ceil(100);
    sorted[(rank.max(1) as usize - 1).min(sorted.len() - 1)]
}

pub fn run(cfg: &Config, role: Role, io: &mut impl Port) -> Result<Summary, String> {
    cfg.validate()?;
    let expected = prepare(cfg, io)?;
    match role {
        Role::Client => client(cfg, io, &expected),
        Role::Server => server(cfg, io, &expected),
    }
}

fn client(cfg: &Config, io: &mut impl Port, expected: &[Vec<u8>]) -> Result<Summary, String> {
    send_frame(io, 0, cfg, Kind::Hello, 0)?;
    io.wait_send(0)?;
    io.wait_recv(0)?;
    check_frame(io.recv_buf(0)?, cfg, Kind::Ready, 0, None)?;

    let end = cfg.warmup + cfg.iterations;
    let ack = 0;
    let mut samples = if cfg.mode == Mode::Latency {
        Vec::with_capacity(cfg.iterations as usize)
    } else {
        Vec::new()
    };
    let mut start = None;
    let mut seq = 0;
    while seq < end {
        let k = batch_len(cfg, seq);
        let measured = seq >= cfg.warmup;
        io.post_recv(ack)?;
        let rtt_start = (measured && cfg.mode == Mode::Latency).then(Instant::now);
        if measured && start.is_none() {
            start = Some(rtt_start.unwrap_or_else(Instant::now));
        }
        for j in 0..k as usize {
            send_frame(io, j, cfg, Kind::Data, seq + j as u32)?;
        }
        for j in 0..k as usize {
            io.wait_send(j)?;
        }
        io.wait_recv(ack)?;
        if let Some(t0) = rtt_start {
            samples.push(t0.elapsed().as_nanos() as u64);
        }
        let echo = if cfg.mode == Mode::Latency {
            Some(expected[0].as_slice())
        } else {
            None
        };
        check_frame(io.recv_buf(ack)?, cfg, Kind::Ack, seq + k - 1, echo)?;
        seq += k;
    }
    let elapsed_ns = start.map_or(0, |t| t.elapsed().as_nanos() as u64);

    let ctl = 0;
    io.post_recv(ctl)?;
    send_frame(io, ctl, cfg, Kind::Finish, end)?;
    io.wait_send(ctl)?;
    io.wait_recv(ctl)?;
    check_frame(io.recv_buf(ctl)?, cfg, Kind::FinishAck, end, None)?;

    samples.sort_unstable();
    Ok(Summary {
        mode: cfg.mode,
        bytes: cfg.bytes,
        depth: cfg.depth,
        iterations: cfg.iterations,
        payload_bytes: cfg.bytes as u64 * cfg.iterations as u64,
        elapsed_ns,
        p50_ns: percentile(&samples, 50),
        p99_ns: percentile(&samples, 99),
    })
}

fn server(cfg: &Config, io: &mut impl Port, expected: &[Vec<u8>]) -> Result<Summary, String> {
    io.wait_recv(0)?;
    check_frame(io.recv_buf(0)?, cfg, Kind::Hello, 0, None)?;
    for slot in 0..batch_len(cfg, 0) as usize {
        io.post_recv(slot)?;
    }
    send_frame(io, 0, cfg, Kind::Ready, 0)?;
    io.wait_send(0)?;

    let end = cfg.warmup + cfg.iterations;
    let ack = 0;
    let mut seq = 0;
    while seq < end {
        let k = batch_len(cfg, seq);
        for (j, body) in expected.iter().take(k as usize).enumerate() {
            io.wait_recv(j)?;
            check_frame(io.recv_buf(j)?, cfg, Kind::Data, seq + j as u32, Some(body))?;
        }
        let next = seq + k;
        if next < end {
            for slot in 0..batch_len(cfg, next) as usize {
                io.post_recv(slot)?;
            }
        } else {
            io.post_recv(0)?;
        }
        send_frame(io, ack, cfg, Kind::Ack, seq + k - 1)?;
        io.wait_send(ack)?;
        seq = next;
    }

    io.wait_recv(0)?;
    check_frame(io.recv_buf(0)?, cfg, Kind::Finish, end, None)?;
    send_frame(io, 0, cfg, Kind::FinishAck, end)?;
    io.wait_send(0)?;
    Ok(Summary {
        mode: cfg.mode,
        bytes: cfg.bytes,
        depth: cfg.depth,
        iterations: cfg.iterations,
        ..Summary::default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;
    use std::sync::mpsc::{channel, Receiver, Sender};
    use std::time::Duration;

    struct Fixture {
        tx: Sender<Vec<u8>>,
        rx: Receiver<Vec<u8>>,
        send: Vec<Vec<u8>>,
        recv: Vec<Vec<u8>>,
        recvs: VecDeque<usize>,
    }

    impl Fixture {
        fn pair(slots: usize, bytes: usize) -> (Self, Self) {
            let (tx_a, rx_a) = channel();
            let (tx_b, rx_b) = channel();
            let mut a = Self::side(tx_a, rx_b, slots, bytes);
            let mut b = Self::side(tx_b, rx_a, slots, bytes);
            a.recvs.push_back(0);
            b.recvs.push_back(0);
            (a, b)
        }

        fn side(tx: Sender<Vec<u8>>, rx: Receiver<Vec<u8>>, slots: usize, bytes: usize) -> Self {
            Self {
                tx,
                rx,
                send: vec![vec![0; bytes]; slots],
                recv: vec![vec![0; bytes]; slots],
                recvs: VecDeque::new(),
            }
        }
    }

    impl Port for Fixture {
        fn send_buf(&mut self, slot: usize) -> Result<&mut [u8], String> {
            self.send
                .get_mut(slot)
                .map(Vec::as_mut_slice)
                .ok_or_else(|| format!("slot {slot}"))
        }
        fn recv_buf(&self, slot: usize) -> Result<&[u8], String> {
            self.recv
                .get(slot)
                .map(Vec::as_slice)
                .ok_or_else(|| format!("slot {slot}"))
        }
        fn post_recv(&mut self, slot: usize) -> Result<(), String> {
            self.recvs.push_back(slot);
            Ok(())
        }
        fn post_send(&mut self, slot: usize, bytes: usize) -> Result<(), String> {
            let frame = self
                .send
                .get(slot)
                .and_then(|s| s.get(..bytes))
                .ok_or_else(|| format!("slot {slot}, bytes {bytes}"))?
                .to_vec();
            self.tx.send(frame).map_err(|_| "peer gone".to_string())
        }
        fn wait_send(&mut self, _slot: usize) -> Result<(), String> {
            Ok(())
        }
        fn wait_recv(&mut self, slot: usize) -> Result<(), String> {
            if self.recvs.pop_front() != Some(slot) {
                return Err(format!("slot {slot} not posted"));
            }
            let frame = self
                .rx
                .recv_timeout(Duration::from_secs(10))
                .map_err(|_| "timeout".to_string())?;
            let dst = self
                .recv
                .get_mut(slot)
                .ok_or_else(|| format!("slot {slot}"))?;
            if frame.len() > self.send[slot].len() {
                return Err("frame exceeds posted receive".into());
            }
            *dst = frame;
            Ok(())
        }
    }

    fn pair_run(cfg: &Config) -> (Summary, Summary) {
        let (mut client, mut server) = Fixture::pair(cfg.depth, cfg.bytes);
        let owned = *cfg;
        let handle = std::thread::spawn(move || run(&owned, Role::Client, &mut client));
        let server = run(cfg, Role::Server, &mut server).unwrap();
        (handle.join().unwrap().unwrap(), server)
    }

    fn cfg(bytes: usize, depth: usize, iterations: u32) -> Config {
        Config {
            mode: Mode::Throughput,
            bytes,
            depth,
            iterations,
            warmup: 0,
        }
    }

    #[test]
    fn latency_round_trips() {
        let config = Config {
            mode: Mode::Latency,
            bytes: 96,
            depth: 1,
            iterations: 6,
            warmup: 2,
        };
        let (client, server) = pair_run(&config);
        assert_eq!(client.payload_bytes, 96 * 6);
        assert!(client.elapsed_ns > 0 && client.p50_ns > 0 && client.p99_ns >= client.p50_ns);
        assert_eq!((server.payload_bytes, server.elapsed_ns), (0, 0));
    }

    #[test]
    fn throughput_windows_handle_uneven_batches() {
        let config = Config {
            mode: Mode::Throughput,
            bytes: 100,
            depth: 4,
            iterations: 10,
            warmup: 3,
        };
        let (client, _) = pair_run(&config);
        assert_eq!(client.payload_bytes, 1000);
        assert!(client.elapsed_ns > 0);
        assert_eq!((client.p50_ns, client.p99_ns), (0, 0));
    }

    #[test]
    fn config_is_checked() {
        assert!(cfg(MIN_BYTES, 1, 1).validate().is_ok());
        assert!(cfg(MAX_BYTES, MAX_DEPTH, 1).validate().is_ok());
        for bad in [
            cfg(MIN_BYTES - 1, 1, 1),
            cfg(MAX_BYTES + 1, 1, 1),
            cfg(MIN_BYTES, 0, 1),
            cfg(MIN_BYTES, MAX_DEPTH + 1, 1),
            cfg(MIN_BYTES, 1, 0),
            cfg(MIN_BYTES, 1, MAX_ITERATIONS + 1),
        ] {
            assert!(bad.validate().is_err(), "{bad:?}");
        }
        assert!(Config {
            warmup: u32::MAX,
            ..cfg(MIN_BYTES, 1, 1)
        }
        .validate()
        .is_err());
        assert!(Config {
            mode: Mode::Latency,
            depth: 2,
            ..cfg(MIN_BYTES, 2, 1)
        }
        .validate()
        .is_err());
    }
}
