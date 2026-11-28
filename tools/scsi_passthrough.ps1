# SPDX-License-Identifier: Apache-2.0
# SCSI_PASS_THROUGH_DIRECT as the storage stack defines it: natural alignment and a
# 16-byte CDB, sizeof == 56 on x64.  A Pack=1 or 32-byte-CDB variant marshals a
# different Length and DeviceIoControl rejects it with error 1306.
$scsiSrc = @'
using System;
using System.Runtime.InteropServices;
public static class NvmeofScsi {
    const uint GENERIC_READ = 0x80000000, GENERIC_WRITE = 0x40000000;
    const uint FILE_SHARE_READ = 1, FILE_SHARE_WRITE = 2;
    const uint OPEN_EXISTING = 3;
    const uint IOCTL_SCSI_PASS_THROUGH_DIRECT = 0x4D014;

    [StructLayout(LayoutKind.Sequential)]
    public struct SPT_DIRECT {
        public ushort Length; public byte ScsiStatus; public byte PathId; public byte TargetId;
        public byte Lun; public byte CdbLength; public byte SenseInfoLength; public byte DataIn;
        public uint DataTransferLength; public uint TimeOutValue; public IntPtr DataBuffer;
        public uint SenseInfoOffset;
        [MarshalAs(UnmanagedType.ByValArray, SizeConst = 16)] public byte[] Cdb;
    }
    [DllImport("kernel32.dll", SetLastError = true, CharSet = CharSet.Unicode)]
    static extern IntPtr CreateFileW(string name, uint access, uint share, IntPtr sa,
                                     uint disp, uint flags, IntPtr tmpl);
    [DllImport("kernel32.dll", SetLastError = true)]
    static extern bool DeviceIoControl(IntPtr h, uint code, IntPtr inBuf, uint inSize,
                                       IntPtr outBuf, uint outSize, out uint ret, IntPtr ov);
    [DllImport("kernel32.dll", SetLastError = true)]
    static extern bool CloseHandle(IntPtr h);

    [DllImport("kernel32.dll", SetLastError = true)]
    static extern IntPtr VirtualAlloc(IntPtr address, UIntPtr size, uint allocation, uint protection);
    [DllImport("kernel32.dll")]
    static extern bool VirtualFree(IntPtr address, UIntPtr size, uint freeType);

    public static string Send(int drive, byte[] cdb) {
        uint transferred;
        return Execute(drive, cdb, null, false, out transferred);
    }

    // READ/WRITE(10) against the isolated RAW test disk. Give SPT_DIRECT a
    // page-aligned buffer and retain the port's actual transfer count on errors.
    public static string Blocks(int drive, uint lba, byte[] data, bool write, bool fua, out uint transferred) {
        if (data == null || data.Length == 0 || data.Length % 512 != 0 || data.Length > 1048576)
            throw new ArgumentException("Expected 1 to 2048 whole test sectors");
        int blocks = data.Length / 512;
        byte[] cdb = { (byte)(write ? 0x2a : 0x28), (byte)(fua ? 8 : 0),
                       (byte)(lba >> 24), (byte)(lba >> 16), (byte)(lba >> 8), (byte)lba,
                       0, (byte)(blocks >> 8), (byte)blocks, 0 };
        return Execute(drive, cdb, data, !write, out transferred);
    }

    public static string Execute(int drive, byte[] cdb, byte[] data, bool read, out uint transferred) {
        transferred = 0;
        if (cdb.Length > 16) throw new Exception("CDB longer than 16 bytes");
        string path = @"\\.\PhysicalDrive" + drive;
        IntPtr h = CreateFileW(path, GENERIC_READ | GENERIC_WRITE, FILE_SHARE_READ | FILE_SHARE_WRITE,
                               IntPtr.Zero, OPEN_EXISTING, 0, IntPtr.Zero);
        if (h == (IntPtr)(-1)) throw new Exception("CreateFile: " + Marshal.GetLastWin32Error());
        try {
            var s = new SPT_DIRECT();
            s.Length = (ushort)Marshal.SizeOf(typeof(SPT_DIRECT));
            s.Cdb = new byte[16];
            s.CdbLength = (byte)cdb.Length;
            Array.Copy(cdb, s.Cdb, cdb.Length);
            s.DataIn = (byte)(data == null ? 2 : (read ? 1 : 0));
            s.TimeOutValue = 120;
            int sz = Marshal.SizeOf(typeof(SPT_DIRECT));
            IntPtr buf = Marshal.AllocHGlobal(sz);
            try {
                if (data != null) {
                    s.DataTransferLength = (uint)data.Length;
                    s.DataBuffer = VirtualAlloc(IntPtr.Zero, (UIntPtr)s.DataTransferLength, 0x3000, 4);
                    if (s.DataBuffer == IntPtr.Zero) throw new OutOfMemoryException();
                    if (!read) Marshal.Copy(data, 0, s.DataBuffer, data.Length);
                }
                Marshal.StructureToPtr(s, buf, false);
                uint ret;
                if (!DeviceIoControl(h, IOCTL_SCSI_PASS_THROUGH_DIRECT, buf, (uint)sz,
                                     buf, (uint)sz, out ret, IntPtr.Zero))
                    throw new Exception("DeviceIoControl: " + Marshal.GetLastWin32Error());
                var r = (SPT_DIRECT)Marshal.PtrToStructure(buf, typeof(SPT_DIRECT));
                transferred = r.DataTransferLength;
                if (data != null && transferred > data.Length) throw new Exception("Invalid SCSI transfer size");
                if (data != null && read && r.ScsiStatus == 0)
                    Marshal.Copy(s.DataBuffer, data, 0, (int)transferred);
                return "ScsiStatus=0x" + r.ScsiStatus.ToString("X2");
            } finally {
                if (s.DataBuffer != IntPtr.Zero) VirtualFree(s.DataBuffer, UIntPtr.Zero, 0x8000);
                Marshal.FreeHGlobal(buf);
            }
        } finally { CloseHandle(h); }
    }
}
'@
if (-not ('NvmeofScsi' -as [type])) { Add-Type -TypeDefinition $scsiSrc -ErrorAction Stop }
