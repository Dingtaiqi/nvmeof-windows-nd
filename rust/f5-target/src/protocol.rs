// SPDX-License-Identifier: Apache-2.0
//! NVMe-oF command semantics with no transport in sight.
//!
//! A transport hands in one 64-byte capsule, the transfer length it framed from
//! the keyed SGL at bytes 32..35, and the payload it read for a data-out command.
//! Controller state, command dispatch and the namespace live here, so the same
//! logic can be driven by the loopback fixture, RDMA, or a unit test.

use crate::namespace::Namespace;

pub const CAP_VALUE: u64 = 31u64 | (1u64 << 16) | (30u64 << 24) | (1u64 << 37);
pub const VS_VALUE: u32 = 0x0001_0400;
pub const CNTLID: u16 = 1;
pub const CRQ_SIZE: u16 = 32;
/// The fixture serves one I/O queue, qid 1; a host asking for more is granted
/// exactly this many.
pub const MAX_IO_QUEUES: u16 = 1;
pub const MAX_XFER: usize = 65_536;
pub const IDENTIFY_SIZE: usize = 4096;
pub const CONNECT_DATA_SIZE: usize = 1024;
pub const SUB_NQN: &str = "nqn.2024-01.local.rdma:windows-nd";
pub const DISC_NQN: &str = "nqn.2014-08.org.nvmexpress.discovery";

const OP_FLUSH: u8 = 0x00;
const OP_WRITE: u8 = 0x01;
const OP_READ: u8 = 0x02;
const OP_WRITE_ZEROES: u8 = 0x08;
const OP_DSM: u8 = 0x09;
const OP_FABRICS: u8 = 0x7f;

const OP_IDENTIFY: u8 = 0x06;
const OP_ABORT: u8 = 0x08;
const OP_SET_FEATURES: u8 = 0x09;
const OP_GET_FEATURES: u8 = 0x0a;
const OP_ASYNC_EVENT: u8 = 0x0c;
const OP_KEEP_ALIVE: u8 = 0x18;

const FCTYPE_PROPERTY_SET: u8 = 0x00;
const FCTYPE_CONNECT: u8 = 0x01;
const FCTYPE_PROPERTY_GET: u8 = 0x04;

const PROP_CAP: u32 = 0x00;
const PROP_VS: u32 = 0x08;
const PROP_CC: u32 = 0x14;
const PROP_CSTS: u32 = 0x1c;

const FID_NUM_QUEUES: u8 = 0x07;
const FID_KATO: u8 = 0x0f;
const FID_VWC: u8 = 0x06;
const FID_ASYNC_EVENT: u8 = 0x0b;
const FID_TEMP_THRESH: u8 = 0x04;

pub const SC_SUCCESS: u8 = 0x00;
pub const SC_INVALID_OPCODE: u8 = 0x01;
pub const SC_INVALID_FIELD: u8 = 0x02;
pub const SC_DATA_XFER_ERROR: u8 = 0x04;
pub const SC_INTERNAL: u8 = 0x06;
pub const SC_INVALID_NS: u8 = 0x0b;
pub const SC_SGL_INVALID_DATA: u8 = 0x0f;
pub const SC_SGL_INVALID_TYPE: u8 = 0x11;
pub const SC_KA_TIMEOUT_INVALID: u8 = 0x1a;
pub const SC_LBA_RANGE: u8 = 0x80;
pub const SC_CONNECT_FORMAT: u8 = 0x80;
pub const SC_CONNECT_INVALID_PARAM: u8 = 0x82;

/// NVMe status word fields, shifted as Linux reads them (`status >> 1`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Status {
    pub sct: u8,
    pub sc: u8,
    pub dnr: bool,
}

impl Status {
    pub const fn generic(sc: u8) -> Status {
        Status {
            sct: 0,
            sc,
            dnr: false,
        }
    }

    pub const fn command(sc: u8) -> Status {
        Status {
            sct: 1,
            sc,
            dnr: false,
        }
    }

    pub const fn dnr(mut self) -> Status {
        self.dnr = true;
        self
    }

    pub const fn ok(self) -> bool {
        self.sct == 0 && self.sc == 0
    }

    /// The 16-bit wire word: phase bit 0, SC in 8:1, SCT in 11:9, DNR in 15.
    pub const fn encode(self) -> u16 {
        (((self.sct as u16) & 7) << 9)
            | ((self.sc as u16) << 1)
            | 1
            | (if self.dnr { 0x8000 } else { 0 })
    }
}

/// Whether a command moves data, and in which direction.  The transport uses
/// this before it decides what to read from the stream; command semantics never
/// touch the socket.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    None,
    ToTarget,
    ToHost,
}

pub struct Reply {
    pub result: u64,
    pub status: Status,
    pub payload: Vec<u8>,
    /// An Async Event is accepted and deliberately left outstanding.
    pub hold: bool,
}

impl Reply {
    fn ok() -> Reply {
        Reply {
            result: 0,
            status: Status::generic(SC_SUCCESS),
            payload: Vec::new(),
            hold: false,
        }
    }

    fn result(result: u64) -> Reply {
        Reply {
            result,
            ..Reply::ok()
        }
    }

    fn err(status: Status) -> Reply {
        Reply {
            result: 0,
            status,
            payload: Vec::new(),
            hold: false,
        }
    }

    fn data(result: u64, payload: Vec<u8>) -> Reply {
        Reply {
            result,
            status: Status::generic(SC_SUCCESS),
            payload,
            hold: false,
        }
    }

    fn held() -> Reply {
        Reply {
            result: 0,
            status: Status::generic(SC_SUCCESS),
            payload: Vec::new(),
            hold: true,
        }
    }
}

pub struct Controller {
    ns: Namespace,
    cntlid: u16,
    enabled: bool,
    admin_connected: bool,
    io_connected: bool,
    io_queues_granted: u16,
    kato_ms: u32,
    discovery: bool,
    csts_shst: bool,
    cc_shn: u32,
    aen_mask: u32,
    pending_aers: u32,
}

impl Controller {
    pub fn new(ns: Namespace) -> Controller {
        Controller {
            ns,
            cntlid: CNTLID,
            enabled: false,
            admin_connected: false,
            io_connected: false,
            io_queues_granted: 0,
            kato_ms: 0,
            discovery: false,
            csts_shst: false,
            cc_shn: 0,
            aen_mask: 0,
            pending_aers: 0,
        }
    }

    pub fn cntlid(&self) -> u16 {
        self.cntlid
    }

    /// Whether this session's admin socket has completed Fabrics Connect.
    pub fn admin_ready(&self) -> bool {
        self.admin_connected
    }

    /// How many I/O queues Set Features Number of Queues has granted.
    pub fn queues_granted(&self) -> u16 {
        self.io_queues_granted
    }

    /// A new admin connection starts a new controller session.  The namespace
    /// file and its identity survive; the register/feature state does not.
    pub fn begin_admin_session(&mut self) {
        self.enabled = false;
        self.admin_connected = false;
        self.io_connected = false;
        self.io_queues_granted = 0;
        self.kato_ms = 0;
        self.discovery = false;
        self.csts_shst = false;
        self.cc_shn = 0;
        self.aen_mask = 0;
        self.pending_aers = 0;
    }

    pub fn direction(&self, qid: u16, cap: &[u8; 64]) -> Direction {
        let op = cap[0];
        if op == OP_FABRICS && cap[4] == FCTYPE_CONNECT {
            return Direction::ToTarget;
        }
        if qid != 0 && (op == OP_WRITE || op == OP_DSM) {
            return Direction::ToTarget;
        }
        if op == OP_READ || op == OP_IDENTIFY {
            return Direction::ToHost;
        }
        Direction::None
    }

    pub fn execute(&mut self, qid: u16, cap: &[u8; 64], sgl_len: usize, data: &[u8]) -> Reply {
        // nvmet checks PSDT (0b01) and the FUSE bits on every capsule.
        if (cap[1] & 0x03) != 0 || (cap[1] & 0xc0) != 0x40 {
            return Reply::err(Status::generic(SC_INVALID_FIELD).dnr());
        }
        // Only the keyed data-block descriptor is meaningful here.
        if cap[39] >> 4 != 4 {
            return Reply::err(Status::generic(SC_SGL_INVALID_TYPE));
        }
        if qid == 0 {
            self.admin(cap, sgl_len, data)
        } else {
            self.io(qid, cap, sgl_len, data)
        }
    }

    fn admin(&mut self, cap: &[u8; 64], sgl_len: usize, data: &[u8]) -> Reply {
        // No admin command may run before this socket's Fabrics Connect.
        if !self.admin_connected && !(cap[0] == OP_FABRICS && cap[4] == FCTYPE_CONNECT) {
            return Reply::err(Status::generic(SC_INVALID_FIELD));
        }
        match cap[0] {
            OP_FABRICS => self.fabrics(cap, sgl_len, data),
            OP_IDENTIFY => self.identify(cap, sgl_len),
            OP_SET_FEATURES => self.features(true, cap, sgl_len),
            OP_GET_FEATURES => self.features(false, cap, sgl_len),
            OP_KEEP_ALIVE => self.keep_alive(),
            OP_ABORT => Reply::result(1),
            OP_ASYNC_EVENT => self.async_event(),
            _ => Reply::err(Status::generic(SC_INVALID_OPCODE)),
        }
    }

    fn io(&mut self, qid: u16, cap: &[u8; 64], sgl_len: usize, data: &[u8]) -> Reply {
        // A Fabrics Connect belongs to the queue its socket carries, and only an
        // admin session that has connected and granted a queue may accept one.
        if cap[0] == OP_FABRICS && cap[4] == FCTYPE_CONNECT {
            if !self.admin_connected || self.io_queues_granted == 0 {
                return Reply::err(Status::command(SC_CONNECT_INVALID_PARAM).dnr());
            }
            return self.connect(qid, cap, sgl_len, data);
        }
        // I/O is dead until the admin connected, granted a queue, and this
        // socket completed its own Connect.
        if !self.admin_connected || !self.io_connected || self.io_queues_granted == 0 {
            return Reply::err(Status::generic(SC_INVALID_FIELD));
        }
        match cap[0] {
            OP_FLUSH => self.flush(),
            OP_WRITE => self.read_write(true, cap, sgl_len, data),
            OP_READ => self.read_write(false, cap, sgl_len, data),
            OP_WRITE_ZEROES => self.write_zeroes(cap, sgl_len),
            OP_DSM => self.dsm(cap, sgl_len, data),
            _ => Reply::err(Status::generic(SC_INVALID_OPCODE)),
        }
    }

    fn fabrics(&mut self, cap: &[u8; 64], sgl_len: usize, data: &[u8]) -> Reply {
        match cap[4] {
            FCTYPE_PROPERTY_SET => self.property_set(cap),
            FCTYPE_PROPERTY_GET => self.property_get(cap),
            FCTYPE_CONNECT => self.connect(0, cap, sgl_len, data),
            _ => Reply::err(Status::generic(SC_INVALID_OPCODE)),
        }
    }

    fn property_set(&mut self, cap: &[u8; 64]) -> Reply {
        if rd32(cap, 44) != PROP_CC {
            return Reply::err(Status::generic(SC_INVALID_FIELD));
        }
        let value = rd64(cap, 48);
        self.enabled = (value & 1) != 0;
        // CC.SHN 0 -> nonzero sets CSTS.SHST; going back clears it.
        let shn = ((value >> 14) & 0x3) as u32;
        if shn != 0 && self.cc_shn == 0 {
            self.csts_shst = true;
        } else if shn == 0 && self.cc_shn != 0 {
            self.csts_shst = false;
        }
        self.cc_shn = shn;
        Reply::ok()
    }

    fn property_get(&self, cap: &[u8; 64]) -> Reply {
        let offset = rd32(cap, 44);
        let eight_byte = (cap[40] & 0x7) == 1;
        if (eight_byte && offset != PROP_CAP) || (!eight_byte && offset == PROP_CAP) {
            return Reply::err(Status::generic(SC_INVALID_FIELD));
        }
        match offset {
            PROP_CAP => Reply::result(CAP_VALUE),
            PROP_VS => Reply::result(u64::from(VS_VALUE)),
            PROP_CC => Reply::result(u64::from(self.enabled as u8)),
            PROP_CSTS => {
                let csts =
                    (if self.enabled { 1u32 } else { 0 }) | (if self.csts_shst { 0x8 } else { 0 });
                Reply::result(u64::from(csts))
            }
            _ => Reply::err(Status::generic(SC_INVALID_FIELD)),
        }
    }

    fn connect(
        &mut self,
        transport_qid: u16,
        cap: &[u8; 64],
        sgl_len: usize,
        data: &[u8],
    ) -> Reply {
        let qid = rd16(cap, 42);
        // The Connect command belongs to the queue its socket carries; a
        // Connect for another qid must not establish this socket.
        if qid != transport_qid {
            return Reply::err(Status::command(SC_CONNECT_INVALID_PARAM).dnr());
        }
        if sgl_len < CONNECT_DATA_SIZE || data.len() < CONNECT_DATA_SIZE {
            return Reply::err(Status::command(SC_CONNECT_FORMAT));
        }
        if qid == 0 {
            // The admin Connect is the only place the host states KATO.
            if self.kato_ms == 0 {
                self.kato_ms = rd32(cap, 48);
            }
            let subnqn = nqn(&data[256..512]);
            self.discovery = subnqn == DISC_NQN.as_bytes();
            if !self.discovery && subnqn != SUB_NQN.as_bytes() {
                return Reply::err(Status::command(SC_CONNECT_INVALID_PARAM).dnr());
            }
            self.admin_connected = true;
            return Reply::result(u64::from(self.cntlid));
        }
        if qid > self.io_queues_granted || rd16(data, 16) != self.cntlid {
            return Reply::err(Status::command(SC_CONNECT_INVALID_PARAM).dnr());
        }
        self.io_connected = true;
        Reply::result(u64::from(self.cntlid))
    }

    fn identify(&self, cap: &[u8; 64], sgl_len: usize) -> Reply {
        let cns = cap[40];
        let nsid = rd32(cap, 4);
        let payload = match cns {
            0x01 => self.identify_ctrl(),
            0x00 if nsid == 1 || nsid == 0xffff_ffff => self.identify_ns(),
            0x02 => {
                let mut list = vec![0u8; IDENTIFY_SIZE];
                wr32(&mut list, 0, 1);
                list
            }
            0x03 => self.identify_descs(),
            0x05 | 0x06 => vec![0u8; IDENTIFY_SIZE],
            _ => return Reply::err(Status::generic(SC_INVALID_FIELD)),
        };
        if sgl_len != IDENTIFY_SIZE {
            return Reply::err(Status::generic(SC_SGL_INVALID_DATA));
        }
        Reply::data(0, payload)
    }

    fn identify_ctrl(&self) -> Vec<u8> {
        let mut id = vec![0u8; IDENTIFY_SIZE];
        wr16(&mut id, 0, 0x15b3);
        wr16(&mut id, 2, 0x103c);
        let serial = b"NDVMEOF0000000000001";
        let serial_len = serial.len().min(20);
        id[4..4 + serial_len].copy_from_slice(&serial[..serial_len]);
        let model = b"NetworkDirect NVMe-oF prototype";
        let model_len = model.len().min(40);
        id[24..24 + model_len].copy_from_slice(&model[..model_len]);
        let firmware = b"0.5.0   ";
        let firmware_len = firmware.len().min(8);
        id[64..64 + firmware_len].copy_from_slice(&firmware[..firmware_len]);
        id[77] = self.ns.mdts;
        wr16(&mut id, 78, self.cntlid);
        id[111] = if self.discovery { 2 } else { 1 };
        wr16(&mut id, 320, 1); // KAS
        id[512] = 0x66; // SQES
        id[513] = 0x44; // CQES
        wr16(&mut id, 514, CRQ_SIZE);
        wr32(&mut id, 516, if self.discovery { 0 } else { 1 }); // NN
        wr16(&mut id, 520, (1 << 2) | (1 << 3)); // ONCS: DSM | Write Zeroes
        id[525] = 1; // VWC: the namespace is a file
        wr32(&mut id, 536, (1 << 0) | (1 << 2)); // SGLS: byte-aligned | keyed
        let subnqn = if self.discovery { DISC_NQN } else { SUB_NQN };
        id[768..768 + subnqn.len()].copy_from_slice(subnqn.as_bytes());
        wr32(&mut id, 1792, if self.discovery { 0 } else { 4 }); // IOCCSZ
        wr32(&mut id, 1796, if self.discovery { 0 } else { 1 }); // IORCSZ
        wr16(&mut id, 1800, 0); // ICDOFF
        id[1803] = 1; // MSDBD
        wr32(&mut id, 80, VS_VALUE);
        id
    }

    fn identify_ns(&self) -> Vec<u8> {
        let mut id = vec![0u8; IDENTIFY_SIZE];
        let blocks = self.ns.blocks;
        wr64(&mut id, 0, blocks);
        wr64(&mut id, 8, blocks);
        wr64(&mut id, 16, blocks);
        id[24] = 1; // NSFEAT.THIN: a deallocated block reads as zero
        id[25] = 0; // NLBAF
        id[26] = 0; // FLBAS
        id[130] = 9; // LBAF[0].DS: 512-byte blocks
        for offset in [64, 66, 68, 70, 72] {
            wr16(&mut id, offset, 7); // 8-block (4 KiB) granularity hints
        }
        id
    }

    fn identify_descs(&self) -> Vec<u8> {
        let mut descs = vec![0u8; IDENTIFY_SIZE];
        descs[0] = 3; // NIDT_UUID
        descs[1] = 16;
        descs[4..20].copy_from_slice(&self.ns.uuid);
        descs[20] = 4; // NIDT_CSI
        descs[21] = 1;
        descs[24] = 0; // CSI NVM
        descs
    }

    fn features(&mut self, is_set: bool, cap: &[u8; 64], sgl_len: usize) -> Reply {
        let fid = rd32(cap, 40) as u8;
        let cdw11 = rd32(cap, 44);
        if !is_set && sgl_len != 0 {
            return Reply::err(Status::generic(SC_SGL_INVALID_DATA).dnr());
        }
        match fid {
            FID_NUM_QUEUES => {
                if is_set {
                    self.io_queues_granted = queue_pairs(cdw11);
                }
                // Zero when nothing has been granted; otherwise the 0-based
                // count this fixture really serves.
                let granted = self.io_queues_granted.saturating_sub(1);
                Reply::result(u64::from(granted) | (u64::from(granted) << 16))
            }
            FID_KATO => {
                if is_set {
                    self.kato_ms = cdw11;
                    // Set is answered in seconds; Get in milliseconds.
                    Reply::result(u64::from(self.kato_ms).div_ceil(1000))
                } else {
                    Reply::result(u64::from(self.kato_ms))
                }
            }
            FID_VWC if !is_set => Reply::result(1),
            FID_VWC => Reply::err(Status::generic(SC_INVALID_FIELD).dnr()),
            FID_ASYNC_EVENT => {
                if is_set {
                    self.aen_mask = cdw11;
                }
                Reply::result(u64::from(self.aen_mask))
            }
            FID_TEMP_THRESH => Reply::err(Status::generic(SC_INVALID_FIELD).dnr()),
            _ => Reply::err(Status::generic(SC_INVALID_FIELD).dnr()),
        }
    }

    fn keep_alive(&self) -> Reply {
        if self.kato_ms == 0 {
            Reply::err(Status::generic(SC_KA_TIMEOUT_INVALID))
        } else {
            Reply::ok()
        }
    }

    fn async_event(&mut self) -> Reply {
        if self.pending_aers < 4 {
            self.pending_aers += 1;
            Reply::held()
        } else {
            Reply::err(Status::command(0x05))
        }
    }

    fn read_write(&mut self, writing: bool, cap: &[u8; 64], sgl_len: usize, data: &[u8]) -> Reply {
        if rd32(cap, 4) != 1 {
            return Reply::err(Status::generic(SC_INVALID_NS));
        }
        let slba = rd64(cap, 40);
        let blocks = u64::from(rd32(cap, 48) & 0xffff) + 1;
        let Some(end) = slba.checked_add(blocks) else {
            return Reply::err(Status::generic(SC_LBA_RANGE));
        };
        if end > self.ns.blocks {
            return Reply::err(Status::generic(SC_LBA_RANGE));
        }
        let Some(bytes64) = blocks.checked_mul(512) else {
            return Reply::err(Status::generic(SC_LBA_RANGE));
        };
        let Ok(bytes) = usize::try_from(bytes64) else {
            return Reply::err(Status::generic(SC_DATA_XFER_ERROR));
        };
        if bytes > MAX_XFER || sgl_len != bytes {
            return Reply::err(Status::generic(SC_DATA_XFER_ERROR));
        }
        let Some(offset) = slba.checked_mul(512) else {
            return Reply::err(Status::generic(SC_LBA_RANGE));
        };
        if writing && data.len() != bytes {
            return Reply::err(Status::generic(SC_DATA_XFER_ERROR));
        }
        if writing {
            if self.ns.write(offset, data).is_err() {
                return Reply::err(Status::generic(SC_INTERNAL));
            }
            // FUA makes this write durable before its completion, just like FLUSH.
            if (rd32(cap, 48) & (1 << 30)) != 0 && self.ns.sync().is_err() {
                return Reply::err(Status::generic(SC_INTERNAL));
            }
            Reply::ok()
        } else {
            match self.ns.read(offset, bytes) {
                Ok(payload) => Reply::data(0, payload),
                Err(_) => Reply::err(Status::generic(SC_INTERNAL)),
            }
        }
    }

    fn write_zeroes(&mut self, cap: &[u8; 64], sgl_len: usize) -> Reply {
        if rd32(cap, 4) != 1 {
            return Reply::err(Status::generic(SC_INVALID_NS));
        }
        // A no-data command must not carry a dptr length.
        if sgl_len != 0 {
            return Reply::err(Status::generic(SC_SGL_INVALID_DATA));
        }
        let slba = rd64(cap, 40);
        let cdw12 = rd32(cap, 48);
        let blocks = u64::from(cdw12 & 0xffff) + 1;
        let Some(end) = slba.checked_add(blocks) else {
            return Reply::err(Status::generic(SC_LBA_RANGE));
        };
        if end > self.ns.blocks {
            return Reply::err(Status::generic(SC_LBA_RANGE));
        }
        let Some(bytes) = blocks.checked_mul(512) else {
            return Reply::err(Status::generic(SC_LBA_RANGE));
        };
        let Some(offset) = slba.checked_mul(512) else {
            return Reply::err(Status::generic(SC_LBA_RANGE));
        };
        // With or without DEAC (bit 25), the range must read back as zeros.
        if self.ns.zero(offset, bytes).is_err() {
            return Reply::err(Status::generic(SC_INTERNAL));
        }
        if (cdw12 & (1 << 30)) != 0 && self.ns.sync().is_err() {
            return Reply::err(Status::generic(SC_INTERNAL));
        }
        Reply::ok()
    }

    fn dsm(&mut self, cap: &[u8; 64], sgl_len: usize, data: &[u8]) -> Reply {
        if rd32(cap, 4) != 1 {
            return Reply::err(Status::generic(SC_INVALID_NS));
        }
        if sgl_len == 0 {
            return Reply::err(Status::generic(SC_SGL_INVALID_TYPE));
        }
        let ranges = usize::from(rd32(cap, 40) as u8) + 1;
        if sgl_len != ranges * 16 {
            return Reply::err(Status::generic(SC_SGL_INVALID_DATA));
        }
        if ranges > 256 || sgl_len > 4096 {
            return Reply::err(Status::generic(SC_INVALID_FIELD));
        }
        if data.len() != sgl_len {
            return Reply::err(Status::generic(SC_SGL_INVALID_DATA));
        }
        // Validate every range before changing anything: a command that names an
        // LBA outside the namespace must change nothing, not half.
        for index in 0..ranges {
            let blocks = u64::from(rd32(data, index * 16 + 4));
            let slba = rd64(data, index * 16 + 8);
            if blocks == 0 {
                continue;
            }
            let Some(end) = slba.checked_add(blocks) else {
                return Reply::err(Status::generic(SC_LBA_RANGE));
            };
            if end > self.ns.blocks {
                return Reply::err(Status::generic(SC_LBA_RANGE));
            }
        }
        // nvmet acts on the command-level AD bit (CDW11 bit 2) and ignores the
        // per-range attributes; so does this target.
        if (rd32(cap, 44) & 0x4) != 0 {
            for index in 0..ranges {
                let blocks = u64::from(rd32(data, index * 16 + 4));
                let slba = rd64(data, index * 16 + 8);
                if blocks == 0 {
                    continue;
                }
                let Some(offset) = slba.checked_mul(512) else {
                    return Reply::err(Status::generic(SC_LBA_RANGE));
                };
                let Some(bytes) = blocks.checked_mul(512) else {
                    return Reply::err(Status::generic(SC_LBA_RANGE));
                };
                if self.ns.zero(offset, bytes).is_err() {
                    return Reply::err(Status::generic(SC_INTERNAL));
                }
            }
        }
        Reply::ok()
    }

    fn flush(&mut self) -> Reply {
        match self.ns.sync() {
            Ok(()) => Reply::ok(),
            Err(_) => Reply::err(Status::generic(SC_INTERNAL)),
        }
    }
}

/// `Set Features Number of Queues` carries zero-based submission and completion
/// counts.  Do the arithmetic before narrowing so 0xffffffff cannot overflow
/// (1 + 65535 fits u32), then clamp to the one queue this fixture serves.
fn queue_pairs(dw: u32) -> u16 {
    let submission = dw & 0xffff;
    let completion = dw >> 16;
    let pairs = 1 + submission.min(completion);
    pairs.min(u32::from(MAX_IO_QUEUES)) as u16
}

fn nqn(field: &[u8]) -> &[u8] {
    let end = field
        .iter()
        .position(|&byte| byte == 0)
        .unwrap_or(field.len());
    &field[..end]
}

fn rd16(bytes: &[u8], offset: usize) -> u16 {
    u16::from_le_bytes([bytes[offset], bytes[offset + 1]])
}

fn rd32(bytes: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes([
        bytes[offset],
        bytes[offset + 1],
        bytes[offset + 2],
        bytes[offset + 3],
    ])
}

fn rd64(bytes: &[u8], offset: usize) -> u64 {
    u64::from_le_bytes([
        bytes[offset],
        bytes[offset + 1],
        bytes[offset + 2],
        bytes[offset + 3],
        bytes[offset + 4],
        bytes[offset + 5],
        bytes[offset + 6],
        bytes[offset + 7],
    ])
}

fn wr16(bytes: &mut [u8], offset: usize, value: u16) {
    bytes[offset..offset + 2].copy_from_slice(&value.to_le_bytes());
}

fn wr32(bytes: &mut [u8], offset: usize, value: u32) {
    bytes[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
}

fn wr64(bytes: &mut [u8], offset: usize, value: u64) {
    bytes[offset..offset + 8].copy_from_slice(&value.to_le_bytes());
}
