# SPDX-License-Identifier: Apache-2.0
"""Run F5's hardware-free file target on loopback, using fresh test images."""
from pathlib import Path
from tempfile import TemporaryDirectory
import argparse
import hashlib
import socket
import struct
import subprocess
import time


def receive(sock, n):
    data = bytearray()
    while len(data) < n:
        part = sock.recv(n - len(data))
        if not part:
            raise EOFError("Target disconnected")
        data.extend(part)
    return bytes(data)


class Queue:
    def __init__(self, sock, qid, controller, subsystem=b"nqn.2024-01.local.rdma:windows-nd"):
        self.sock = sock
        self.cid = 0
        sock.settimeout(8)
        sock.sendall(struct.pack("<5H22x", 0, qid, 16, 15, controller))
        assert struct.unpack_from("<HH", receive(sock, 32)) == (0, 32)
        connect = bytearray(1024)
        connect[:16] = bytes(range(1, 17))
        struct.pack_into("<H", connect, 16, controller if qid else 0xffff)
        host = b"nqn.2026-11.test:peer"
        connect[256:256+len(subsystem)] = subsystem
        connect[512:512+len(host)] = host
        self.id = self.command(0x7f, 1, (qid << 16) | (15 << 32), 0 if qid else 120000, data=connect)[0] & 0xffff

    def command(self, opcode, nsid, dw10=0, dw12=0, data=b"", read=0, expected=0, dnr=None):
        self.cid += 1
        sqe = bytearray(64)
        struct.pack_into("<BBHI", sqe, 0, opcode, 0x40, self.cid, nsid)
        size = read or len(data)
        sqe[32:35] = size.to_bytes(3, "little")
        sqe[39] = 0x40
        struct.pack_into("<QI", sqe, 40, dw10, dw12)
        self.sock.sendall(sqe + data)
        result, _, _, cid, status = struct.unpack("<Q4H", receive(self.sock, 16))
        assert cid == self.cid and ((status >> 1) & 0x7ff) == expected, (hex(opcode), cid, hex(status))
        if dnr is not None:
            assert bool(status & 0x8000) == dnr, (hex(opcode), cid, hex(status))
        return result, receive(self.sock, read) if not expected else b""


def check_discovery(sock):
    discovery = Queue(sock, 0, 0, b"nqn.2014-08.org.nvmexpress.discovery")
    discovery.command(0x7f, 0, 0x14 << 32, 0x460001)
    for operation in (9, 10):  # Set Features and Get Features
        for feature in (6, 7):
            discovery.command(operation, 0, feature, expected=2, dnr=True)
    change_mask = 1 << 31
    assert discovery.command(9, 0, 0x0b | (change_mask << 32))[0] == change_mask
    discovery.command(9, 0, 0x0b | (1 << 32), expected=2, dnr=True)
    assert discovery.command(10, 0, 0x0b)[0] == change_mask
    assert discovery.command(10, 0, 0x0f)[0] == 120000


def bulk_readback(io, size, chunk):
    digest = hashlib.sha256()
    for offset in range(0, size, chunk):
        digest.update(io.command(2, 1, offset // 512, chunk // 512 - 1, read=chunk)[1])
    return digest.digest()


def check_bulk(io, image, size, chunk):
    source = hashlib.sha256()
    for offset in range(0, size, chunk):
        data = hashlib.shake_256(offset.to_bytes(8, "little")).digest(chunk)
        source.update(data)
        io.command(1, 1, offset // 512, chunk // 512 - 1, data=data)
    io.command(0, 1)
    disk = hashlib.sha256()
    with image.open("rb") as backing:
        for data in iter(lambda: backing.read(1 << 20), b""):
            disk.update(data)
    assert source.digest() == disk.digest() == bulk_readback(io, size, chunk)
    print(f"PASS {size} bytes: input, flushed image and readback SHA-256 {source.hexdigest()}")
    return source.digest()


def exercise(exe, image, size, bulk=False):
    with image.open("xb") as f:
        f.truncate(size)
    with socket.socket() as probe:
        probe.bind(("127.0.0.1", 0))
        port = probe.getsockname()[1]
    with (image.parent / "server.log").open("wb") as log:
        p = subprocess.Popen([exe, "-simpeer", str(port), image], stdout=log, stderr=log)
        try:
            for attempt in range(100):
                if p.poll() is not None:
                    raise RuntimeError(f"Target exited: {p.returncode}")
                try:
                    admin_sock = socket.create_connection(("127.0.0.1", port), 1)
                    break
                except ConnectionRefusedError:
                    time.sleep(.05)
            else:
                raise TimeoutError("Target did not start")
            with admin_sock:
                admin = Queue(admin_sock, 0, 0)
                try:
                    with image.open("r+b"):
                        raise AssertionError("A competing writer opened the active namespace")
                except PermissionError:
                    pass
                admin.command(0x7f, 0, 0x14 << 32, 0x460001)
                _, ctrl = admin.command(6, 0, 1, read=4096)
                assert ctrl[77] == (5 if size > 48*1024**2 else 0)
                _, ns = admin.command(6, 1, 0, read=4096)
                assert int.from_bytes(ns[:8], "little") == size // 512
                _, ids = admin.command(6, 1, 3, read=4096)
                assert ids[:2] == bytes([3, 16]) and ids[4:20] != bytes(16)
                admin.command(9, 0, 7)
                with socket.create_connection(("127.0.0.1", port), 3) as sock:
                    io = Queue(sock, 1, admin.id)
                    lba = size // 512 - 4
                    blocks = b"".join(bytes([v])*512 for v in range(1, 5))
                    io.command(1, 1, lba, (1 << 30) | 3, data=blocks)
                    with image.open("rb") as f:
                        f.seek(lba * 512)
                        assert f.read(len(blocks)) == blocks
                    # Reject the entire DSM command if any range is outside the image.
                    spans = struct.pack("<IIQIIQ", 0, 1, lba, 0, 1, size // 512)
                    io.command(9, 1, 1 | (4 << 32), data=spans, expected=0x80)
                    assert io.command(2, 1, lba, 3, read=2048)[1] == blocks
                    # An AD bit in a range alone does not request deallocation.
                    io.command(9, 1, data=struct.pack("<IIQ", 4, 1, lba))
                    assert io.command(2, 1, lba, 3, read=2048)[1] == blocks
                    # One DSM block, followed by one Write Zeroes FUA block.
                    io.command(9, 1, 4 << 32, data=struct.pack("<IIQ", 0, 1, lba+1))
                    io.command(8, 1, lba+2, 1 << 30)
                    io.command(0, 1)
                    expected = blocks[:512] + bytes(1024) + blocks[-512:]
                    assert io.command(2, 1, lba, 3, read=2048)[1] == expected
                    with image.open("rb") as f:
                        f.seek(lba * 512)
                        assert f.read(2048) == expected
                    io.command(2, 1, (1 << 64) - 1, 1, read=1024, expected=0x80)
                    if size > 48*1024**2:
                        # Declared block count exceeds both the SGL and transfer limit.
                        io.command(2, 1, 0, 256, read=512, expected=4)
                    if bulk:
                        chunk = 65536
                        digest = check_bulk(io, image, size, chunk)
            if bulk:
                with socket.create_connection(("127.0.0.1", port), 3) as sock:
                    admin = Queue(sock, 0, 0)
                    admin.command(0x7f, 0, 0x14 << 32, 0x460001)
                    admin.command(9, 0, 7)
                    with socket.create_connection(("127.0.0.1", port), 3) as io_sock:
                        assert bulk_readback(Queue(io_sock, 1, admin.id), size, chunk) == digest
                print(f"PASS {size} bytes: fresh controller readback on the same target process")
            with socket.create_connection(("127.0.0.1", port), 3) as sock:
                check_discovery(sock)
        finally:
            p.terminate()
            p.wait(timeout=5)
    print(f"PASS {size} bytes: FUA, bounded DSM and Write Zeroes, Flush, readback, invalid LBA")


if __name__ == "__main__":
    args = argparse.ArgumentParser()
    args.add_argument("f5_interop", type=Path)
    args.add_argument("--bulk", action="store_true", help="Also write and verify a full 128 MiB image")
    options = args.parse_args()
    exe = options.f5_interop.resolve(strict=True)
    with TemporaryDirectory() as tmp:
        for size in (2*1024**2, 64*1024**2):
            exercise(exe, Path(tmp) / f"{size}.img", size)
        if options.bulk:
            exercise(exe, Path(tmp) / "bulk.img", 128 * 1024**2, bulk=True)
