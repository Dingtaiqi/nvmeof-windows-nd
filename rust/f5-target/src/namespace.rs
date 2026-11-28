// SPDX-License-Identifier: Apache-2.0
//! The one file behind the namespace.
//!
//! Windows-only on purpose: the namespace UUID is derived from the identity the
//! handle exposes (volume serial, full 128-bit file ID, creation time) and hashed
//! with CNG.  There is deliberately no path-based fallback, so two hard links to
//! the same file agree and a rename keeps the identity.
//!
//! The file is opened read/write with FILE_SHARE_READ: a second writer is refused
//! by Windows (the fixture asserts PermissionError), while a read-only observer can
//! still inspect the image mid-run.  Every access is positional, so admin and I/O
//! commands never share a file pointer.

use std::fs::{File, OpenOptions};
use std::io;
use std::os::windows::fs::{FileExt, OpenOptionsExt};
use std::os::windows::io::AsRawHandle;
use std::path::Path;

pub const BLOCK_BYTES: u64 = 512;

/// The size a new (or empty) image is created at, and the boundary between the
/// small cached-image behaviour and the streamed large-image behaviour.
const DEFAULT_IMAGE_BYTES: u64 = 48 * 1024 * 1024;
const ZERO_CHUNK: usize = 64 * 1024;
const FILE_SHARE_READ: u32 = 0x0000_0001;

pub struct Namespace {
    file: File,
    pub size: u64,
    pub blocks: u64,
    /// Identify Controller MDTS: the reference advertises 128 KiB (5) only when
    /// the image is streamed (`size > 48 MiB`), otherwise "no limit" (0).
    pub mdts: u8,
    /// Stable for a given file (volume serial + file ID + creation time),
    /// distinct between files, and unchanged across a restart of the target.
    pub uuid: [u8; 16],
    /// Large images zero with FSCTL_SET_ZERO_DATA, which keeps DSM ranges
    /// effectively sparse.  Small images zero with bounded writes.
    streaming: bool,
}

impl Namespace {
    pub fn open(path: &Path) -> io::Result<Namespace> {
        let mut options = OpenOptions::new();
        options
            .read(true)
            .write(true)
            .create(true)
            // FILE_SHARE_READ: readers may observe, writers may not open.
            .share_mode(FILE_SHARE_READ);
        let file = options.open(path)?;

        // C++ rejects anything that is not a regular file before touching it.
        let standard = file_standard_info(&file)?;
        if standard.number_of_links == 0 || standard.directory != 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "namespace image must be a regular file",
            ));
        }

        // Identity comes from the handle before any size change, exactly as
        // nsFileIdentity does in src/f5_interop.cpp.
        let uuid = file_uuid(&file)?;

        let mut size = u64::try_from(standard.end_of_file).map_err(|_| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "namespace image reports a negative size",
            )
        })?;
        if size == 0 {
            // A new file: make it the full fixture size so the host has
            // somewhere to format.
            file.set_len(DEFAULT_IMAGE_BYTES)?;
            size = DEFAULT_IMAGE_BYTES;
        }
        // An existing image must contain whole sectors.  This check happens
        // before anything that could modify it.
        if size % BLOCK_BYTES != 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "namespace image size is not a whole number of 512-byte sectors",
            ));
        }
        let blocks = size / BLOCK_BYTES;
        let streaming = size > DEFAULT_IMAGE_BYTES;
        Ok(Namespace {
            file,
            size,
            blocks,
            mdts: if streaming { 5 } else { 0 },
            uuid,
            streaming,
        })
    }

    /// Reads exactly `len` bytes.  The namespace size is the file size, so a
    /// range inside it must be fully backed: a short read is an error, never a
    /// silent zero tail.
    pub fn read(&self, offset: u64, len: usize) -> io::Result<Vec<u8>> {
        self.range_end(offset, len as u64)?;
        let mut buffer = vec![0u8; len];
        read_at(&self.file, &mut buffer, offset)?;
        Ok(buffer)
    }

    pub fn read_into(&self, offset: u64, data: &mut [u8]) -> io::Result<()> {
        self.range_end(offset, data.len() as u64)?;
        read_at(&self.file, data, offset)
    }

    pub fn write(&self, offset: u64, data: &[u8]) -> io::Result<()> {
        self.range_end(offset, data.len() as u64)?;
        write_at(&self.file, data, offset)
    }

    fn range_end(&self, offset: u64, len: u64) -> io::Result<u64> {
        offset
            .checked_add(len)
            .filter(|&end| end <= self.size)
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "range is outside the namespace",
                )
            })
    }

    /// Zeroes `len` bytes.  Large images deallocate with FSCTL_SET_ZERO_DATA so
    /// a deallocated DSM range stays sparse; small images write bounded chunks.
    pub fn zero(&self, offset: u64, len: u64) -> io::Result<()> {
        if len == 0 {
            return Ok(());
        }
        let end = self.range_end(offset, len)?;
        if self.streaming {
            return zero_range(&self.file, offset, end);
        }
        let zeros = [0u8; ZERO_CHUNK];
        let mut done = 0u64;
        while done < len {
            let chunk = std::cmp::min(ZERO_CHUNK as u64, len - done) as usize;
            write_at(&self.file, &zeros[..chunk], offset + done)?;
            done += chunk as u64;
        }
        Ok(())
    }

    pub fn sync(&self) -> io::Result<()> {
        self.file.sync_all()
    }
}

fn read_at(file: &File, buffer: &mut [u8], offset: u64) -> io::Result<()> {
    let mut filled = 0usize;
    while filled < buffer.len() {
        let read = file.seek_read(&mut buffer[filled..], offset + filled as u64)?;
        if read == 0 {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "short namespace read",
            ));
        }
        filled += read;
    }
    Ok(())
}

fn write_at(file: &File, mut buffer: &[u8], mut offset: u64) -> io::Result<()> {
    while !buffer.is_empty() {
        let written = file.seek_write(buffer, offset)?;
        if written == 0 {
            return Err(io::Error::new(
                io::ErrorKind::WriteZero,
                "short namespace write",
            ));
        }
        buffer = &buffer[written..];
        offset += written as u64;
    }
    Ok(())
}

#[repr(C)]
#[allow(dead_code)]
struct FileStandardInfo {
    allocation_size: i64,
    end_of_file: i64,
    number_of_links: u32,
    delete_pending: u8,
    directory: u8,
}

#[repr(C)]
struct FileIdInfo {
    volume_serial_number: u64,
    identifier: [u8; 16],
}

#[repr(C)]
#[allow(dead_code)]
struct FileBasicInfo {
    creation_time: i64,
    last_access_time: i64,
    last_write_time: i64,
    change_time: i64,
    file_attributes: u32,
}

#[repr(C)]
#[allow(dead_code)]
struct FileZeroDataInformation {
    file_offset: i64,
    beyond_final_zero: i64,
}

const FILE_STANDARD_INFO_CLASS: i32 = 1; // FileStandardInfo
const FILE_BASIC_INFO_CLASS: i32 = 0; // FileBasicInfo
const FILE_ID_INFO_CLASS: i32 = 18; // FileIdInfo
const FSCTL_SET_ZERO_DATA: u32 = 0x0009_80c8;

#[allow(non_snake_case)]
#[link(name = "kernel32")]
extern "system" {
    fn GetFileInformationByHandleEx(
        handle: *mut std::ffi::c_void,
        class: i32,
        information: *mut std::ffi::c_void,
        size: u32,
    ) -> i32;
    fn DeviceIoControl(
        device: *mut std::ffi::c_void,
        control_code: u32,
        in_buffer: *mut std::ffi::c_void,
        in_size: u32,
        out_buffer: *mut std::ffi::c_void,
        out_size: u32,
        bytes_returned: *mut u32,
        overlapped: *mut std::ffi::c_void,
    ) -> i32;
}

#[allow(non_snake_case)]
#[link(name = "bcrypt")]
extern "system" {
    fn BCryptOpenAlgorithmProvider(
        algorithm: *mut *mut std::ffi::c_void,
        algorithm_id: *const u16,
        implementation: *const u16,
        flags: u32,
    ) -> i32;
    fn BCryptCloseAlgorithmProvider(algorithm: *mut std::ffi::c_void, flags: u32) -> i32;
    fn BCryptHash(
        algorithm: *mut std::ffi::c_void,
        secret: *mut u8,
        secret_len: u32,
        input: *mut u8,
        input_len: u32,
        output: *mut u8,
        output_len: u32,
    ) -> i32;
}

fn file_standard_info(file: &File) -> io::Result<FileStandardInfo> {
    let mut info = std::mem::MaybeUninit::<FileStandardInfo>::zeroed();
    let ok = unsafe {
        GetFileInformationByHandleEx(
            file.as_raw_handle(),
            FILE_STANDARD_INFO_CLASS,
            info.as_mut_ptr().cast(),
            std::mem::size_of::<FileStandardInfo>() as u32,
        )
    };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(unsafe { info.assume_init() })
}

/// The exact C++ namespace UUID:
///   identity[0..8]  = VolumeSerialNumber, little-endian
///   identity[8..24] = FileId.Identifier, 16 raw bytes
///   identity[24..32]= CreationTime.QuadPart, little-endian
/// SHA-256 of those 32 bytes, first 16 bytes, then UUIDv8 + RFC 4122 variant.
fn file_uuid(file: &File) -> io::Result<[u8; 16]> {
    let mut id = std::mem::MaybeUninit::<FileIdInfo>::zeroed();
    let ok = unsafe {
        GetFileInformationByHandleEx(
            file.as_raw_handle(),
            FILE_ID_INFO_CLASS,
            id.as_mut_ptr().cast(),
            std::mem::size_of::<FileIdInfo>() as u32,
        )
    };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    let id = unsafe { id.assume_init() };

    let mut basic = std::mem::MaybeUninit::<FileBasicInfo>::zeroed();
    let ok = unsafe {
        GetFileInformationByHandleEx(
            file.as_raw_handle(),
            FILE_BASIC_INFO_CLASS,
            basic.as_mut_ptr().cast(),
            std::mem::size_of::<FileBasicInfo>() as u32,
        )
    };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    let basic = unsafe { basic.assume_init() };

    let mut identity = [0u8; 32];
    identity[0..8].copy_from_slice(&id.volume_serial_number.to_le_bytes());
    identity[8..24].copy_from_slice(&id.identifier);
    identity[24..32].copy_from_slice(&basic.creation_time.to_le_bytes());

    let digest = sha256(&identity)?;
    let mut uuid = [0u8; 16];
    uuid.copy_from_slice(&digest[..16]);
    uuid[6] = (uuid[6] & 0x0f) | 0x80; // UUIDv8, application-defined layout
    uuid[8] = (uuid[8] & 0x3f) | 0x80; // RFC 4122 variant
    Ok(uuid)
}

fn sha256(input: &[u8]) -> io::Result<[u8; 32]> {
    // BCRYPT_SHA256_ALGORITHM, UTF-16LE.
    const SHA256: [u16; 7] = [0x0053, 0x0048, 0x0041, 0x0032, 0x0035, 0x0036, 0x0000];
    let mut algorithm: *mut std::ffi::c_void = std::ptr::null_mut();
    let status = unsafe {
        BCryptOpenAlgorithmProvider(&mut algorithm, SHA256.as_ptr(), std::ptr::null(), 0)
    };
    if status < 0 {
        return Err(bcrypt_error("BCryptOpenAlgorithmProvider", status));
    }
    let mut digest = [0u8; 32];
    let status = unsafe {
        BCryptHash(
            algorithm,
            std::ptr::null_mut(),
            0,
            input.as_ptr() as *mut u8,
            input.len() as u32,
            digest.as_mut_ptr(),
            digest.len() as u32,
        )
    };
    unsafe { BCryptCloseAlgorithmProvider(algorithm, 0) };
    if status < 0 {
        return Err(bcrypt_error("BCryptHash", status));
    }
    Ok(digest)
}

fn bcrypt_error(operation: &str, status: i32) -> io::Error {
    io::Error::other(format!("{operation} failed: NTSTATUS 0x{status:08X}"))
}

fn zero_range(file: &File, offset: u64, end: u64) -> io::Result<()> {
    let mut info = FileZeroDataInformation {
        file_offset: i64::try_from(offset).map_err(|_| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "namespace zero offset is too large",
            )
        })?,
        beyond_final_zero: i64::try_from(end).map_err(|_| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "namespace zero end is too large",
            )
        })?,
    };
    let mut returned = 0u32;
    let ok = unsafe {
        DeviceIoControl(
            file.as_raw_handle(),
            FSCTL_SET_ZERO_DATA,
            (&mut info as *mut FileZeroDataInformation).cast(),
            std::mem::size_of::<FileZeroDataInformation>() as u32,
            std::ptr::null_mut(),
            0,
            &mut returned,
            std::ptr::null_mut(),
        )
    };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}
