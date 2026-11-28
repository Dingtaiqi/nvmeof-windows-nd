// SPDX-License-Identifier: Apache-2.0
//! Namespace command validation and data-path semantics.
//!
//! The Rust fixture and the opt-in C++ file backend both run Read, Write,
//! Write Zeroes and DSM through these functions, so the two targets agree on
//! status codes, precedence and range arithmetic.  Nothing here allocates or
//! touches a transport: C++ passes scalar capsule fields and a borrowed range
//! list, the fixture passes the same fields from its 64-byte capsule.

use crate::namespace::Namespace;
use crate::protocol::{
    rd32, rd64, SC_DATA_XFER_ERROR, SC_INTERNAL, SC_INVALID_FIELD, SC_INVALID_NS, SC_LBA_RANGE,
    SC_SGL_INVALID_DATA, SC_SGL_INVALID_TYPE, SC_SUCCESS,
};

pub const BLOCK_BYTES: u64 = crate::namespace::BLOCK_BYTES;

/// One DSM range descriptor: context attributes, block count, 64-bit LBA.
pub const DSM_RANGE_BYTES: usize = 16;

/// The DSM range count field is one byte, so 256 ranges is the largest list.
pub const DSM_MAX_RANGES: u32 = 256;

/// The C++ target's DSM landing buffer; 256 descriptors of 16 bytes.
pub const DSM_MAX_BYTES: usize = 4096;

/// Command-level DSM deallocate bit (CDW11 bit 2).
pub const DSM_AD: u32 = 0x4;

/// A validated data range in bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Range {
    pub offset: u64,
    pub bytes: u32,
}

/// Validate a Read or Write.
///
/// `exact_sgl_len` is the standalone fixture's rule (the SGL length must equal
/// the command length, and the 64 KiB MDTS caps it).  The C++ target's rule is
/// the historical minimum-length check with a caller-supplied hardware/cache
/// cap, so it passes `false` and e.g. 128 KiB while streaming a file.
pub fn validate_read_write(
    nsid: u32,
    slba: u64,
    nlb_minus_one: u32,
    sgl_len: Option<usize>,
    ns_blocks: u64,
    exact_sgl_len: bool,
    max_bytes: u64,
) -> Result<Range, u8> {
    if nsid != 1 {
        return Err(SC_INVALID_NS);
    }
    let blocks = u64::from(nlb_minus_one) + 1;
    let Some(end) = slba.checked_add(blocks) else {
        return Err(SC_LBA_RANGE);
    };
    if end > ns_blocks {
        return Err(SC_LBA_RANGE);
    }
    let Some(bytes64) = blocks.checked_mul(BLOCK_BYTES) else {
        return Err(SC_LBA_RANGE);
    };
    let Some(offset) = slba.checked_mul(BLOCK_BYTES) else {
        return Err(SC_LBA_RANGE);
    };
    let Some(sgl_len) = sgl_len else {
        return Err(SC_SGL_INVALID_TYPE);
    };
    let length_ok = if exact_sgl_len {
        sgl_len as u64 == bytes64
    } else {
        sgl_len as u64 >= bytes64
    };
    if bytes64 > max_bytes || !length_ok {
        return Err(SC_DATA_XFER_ERROR);
    }
    let Ok(bytes) = u32::try_from(bytes64) else {
        return Err(SC_DATA_XFER_ERROR);
    };
    Ok(Range { offset, bytes })
}

/// Validate a Write Zeroes.  A no-data command must not carry a dptr length.
pub fn validate_write_zeroes(
    nsid: u32,
    slba: u64,
    nlb_minus_one: u32,
    sgl_len: usize,
    ns_blocks: u64,
) -> Result<Range, u8> {
    if nsid != 1 {
        return Err(SC_INVALID_NS);
    }
    if sgl_len != 0 {
        return Err(SC_SGL_INVALID_DATA);
    }
    let blocks = u64::from(nlb_minus_one) + 1;
    let Some(end) = slba.checked_add(blocks) else {
        return Err(SC_LBA_RANGE);
    };
    if end > ns_blocks {
        return Err(SC_LBA_RANGE);
    }
    let Some(bytes) = blocks.checked_mul(BLOCK_BYTES) else {
        return Err(SC_LBA_RANGE);
    };
    let Some(offset) = slba.checked_mul(BLOCK_BYTES) else {
        return Err(SC_LBA_RANGE);
    };
    let Ok(bytes) = u32::try_from(bytes) else {
        return Err(SC_DATA_XFER_ERROR);
    };
    Ok(Range { offset, bytes })
}

/// Validate every DSM descriptor without changing anything.
///
/// A command that names an LBA outside the namespace must change nothing, not
/// half, so the whole list is checked before `dsm` zeroes its first range.
fn validate_dsm(
    nsid: u32,
    nlb_minus_one: u32,
    sgl_present: bool,
    sgl_len: usize,
    data: &[u8],
    ns_blocks: u64,
) -> Result<u32, u8> {
    if nsid != 1 {
        return Err(SC_INVALID_NS);
    }
    if !sgl_present {
        return Err(SC_SGL_INVALID_TYPE);
    }
    let ranges = (nlb_minus_one & 0xff) + 1;
    let expected = ranges as usize * DSM_RANGE_BYTES;
    if sgl_len != expected {
        return Err(SC_SGL_INVALID_DATA);
    }
    if ranges > DSM_MAX_RANGES || sgl_len > DSM_MAX_BYTES {
        return Err(SC_INVALID_FIELD);
    }
    if data.len() != sgl_len {
        return Err(SC_SGL_INVALID_DATA);
    }
    for index in 0..ranges as usize {
        let blocks = u64::from(rd32(data, index * DSM_RANGE_BYTES + 4));
        let slba = rd64(data, index * DSM_RANGE_BYTES + 8);
        if blocks == 0 {
            continue;
        }
        let Some(end) = slba.checked_add(blocks) else {
            return Err(SC_LBA_RANGE);
        };
        if end > ns_blocks {
            return Err(SC_LBA_RANGE);
        }
        if slba.checked_mul(BLOCK_BYTES).is_none() || blocks.checked_mul(BLOCK_BYTES).is_none() {
            return Err(SC_LBA_RANGE);
        }
    }
    Ok(ranges)
}

/// Validate a DSM list and, when the command-level AD bit is set, zero every
/// non-empty range.  Returns the status and how many bytes were zeroed; the
/// count is still returned when a later range fails, matching the C++ loop.
pub fn dsm(
    namespace: &Namespace,
    nsid: u32,
    nlb_minus_one: u32,
    attr: u32,
    sgl_present: bool,
    sgl_len: usize,
    data: &[u8],
) -> (u8, u64) {
    let ranges = match validate_dsm(
        nsid,
        nlb_minus_one,
        sgl_present,
        sgl_len,
        data,
        namespace.blocks,
    ) {
        Ok(ranges) => ranges,
        Err(sc) => return (sc, 0),
    };
    // nvmet acts on the command-level bit and ignores per-range attributes.
    if (attr & DSM_AD) == 0 {
        return (SC_SUCCESS, 0);
    }
    let mut zeroed = 0u64;
    for index in 0..ranges as usize {
        let blocks = u64::from(rd32(data, index * DSM_RANGE_BYTES + 4));
        if blocks == 0 {
            continue;
        }
        let slba = rd64(data, index * DSM_RANGE_BYTES + 8);
        // Validation above proved both multiplications fit.
        let offset = slba * BLOCK_BYTES;
        let bytes = blocks * BLOCK_BYTES;
        if namespace.zero(offset, bytes).is_err() {
            return (SC_INTERNAL, zeroed);
        }
        zeroed += bytes;
    }
    (SC_SUCCESS, zeroed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::MAX_XFER;

    #[test]
    fn nsid_is_checked_before_the_range() {
        assert_eq!(
            validate_read_write(2, u64::MAX, 0, Some(512), 100, true, MAX_XFER as u64),
            Err(SC_INVALID_NS)
        );
    }

    #[test]
    fn overflow_and_bounds_are_lba_range() {
        assert_eq!(
            validate_read_write(1, u64::MAX, 1, Some(512), 100, true, MAX_XFER as u64),
            Err(SC_LBA_RANGE)
        );
        assert_eq!(
            validate_read_write(1, 99, 1, Some(512), 100, true, MAX_XFER as u64),
            Err(SC_LBA_RANGE)
        );
    }

    #[test]
    fn missing_sgl_precedes_length() {
        assert_eq!(
            validate_read_write(1, 0, 0, None, 100, true, MAX_XFER as u64),
            Err(SC_SGL_INVALID_TYPE)
        );
    }

    #[test]
    fn standalone_requires_exact_64k() {
        assert!(
            validate_read_write(1, 0, 127, Some(MAX_XFER), 1000, true, MAX_XFER as u64).is_ok()
        );
        assert_eq!(
            validate_read_write(1, 0, 127, Some(MAX_XFER + 1), 1000, true, MAX_XFER as u64),
            Err(SC_DATA_XFER_ERROR)
        );
    }

    #[test]
    fn cpp_streaming_allows_a_longer_sgl_but_caps_at_128k() {
        assert!(validate_read_write(1, 0, 255, Some(200_000), 1000, false, 128 * 1024).is_ok());
        assert_eq!(
            validate_read_write(1, 0, 256, Some(131_584), 1000, false, 128 * 1024),
            Err(SC_DATA_XFER_ERROR)
        );
    }

    #[test]
    fn write_zeroes_rejects_payload_before_range() {
        assert_eq!(
            validate_write_zeroes(1, 0, 0, 1, 100),
            Err(SC_SGL_INVALID_DATA)
        );
        assert_eq!(validate_write_zeroes(1, 100, 0, 0, 100), Err(SC_LBA_RANGE));
    }

    #[test]
    fn dsm_checks_every_descriptor_before_returning() {
        let mut list = [0u8; 32];
        list[4..8].copy_from_slice(&1u32.to_le_bytes());
        list[8..16].copy_from_slice(&0u64.to_le_bytes());
        list[20..24].copy_from_slice(&1u32.to_le_bytes());
        list[24..32].copy_from_slice(&100u64.to_le_bytes());
        assert_eq!(
            validate_dsm(1, 1, true, list.len(), &list, 100),
            Err(SC_LBA_RANGE)
        );
    }
}
