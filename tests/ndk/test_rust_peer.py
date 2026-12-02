# SPDX-License-Identifier: Apache-2.0
"""Hang, identity and large-image regressions for the Rust F5 fixture."""
import argparse
from contextlib import contextmanager
import ctypes
import ctypes.wintypes
import msvcrt
from pathlib import Path
import socket
import struct
import subprocess
from tempfile import TemporaryDirectory
import time

from test_windows_peer import Queue, check_discovery

LBA = (1 << 32) + 2048
IMAGE_SIZE = (LBA + 4096) * 512


def create_sparse_image(path):
    path.touch(exist_ok=False)
    subprocess.run(["fsutil", "sparse", "setflag", str(path)], check=True, capture_output=True)
    # SetEndOfFile preserves the sparse extent. The Python CRT truncate may
    # stream zeros to the whole file when extending it.
    kernel = ctypes.WinDLL("kernel32", use_last_error=True)
    seek = kernel.SetFilePointerEx
    seek.argtypes = (ctypes.wintypes.HANDLE, ctypes.c_longlong, ctypes.c_void_p, ctypes.wintypes.DWORD)
    seek.restype = ctypes.wintypes.BOOL
    end = kernel.SetEndOfFile
    end.argtypes = (ctypes.wintypes.HANDLE,)
    end.restype = ctypes.wintypes.BOOL
    with path.open("r+b") as file:
        handle = msvcrt.get_osfhandle(file.fileno())
        if not seek(handle, IMAGE_SIZE, None, 0) or not end(handle):
            raise ctypes.WinError(ctypes.get_last_error())
    assert path.stat().st_size == IMAGE_SIZE


def connect(port):
    sock = socket.create_connection(("127.0.0.1", port), 2)
    sock.settimeout(4)
    return sock


@contextmanager
def peer(exe, image):
    with socket.socket() as probe:
        probe.bind(("127.0.0.1", 0))
        port = probe.getsockname()[1]
    with image.with_suffix(".log").open("wb") as log:
        process = subprocess.Popen([exe, "-simpeer", str(port), image], stdout=log, stderr=log)
        try:
            for _ in range(100):
                if process.poll() is not None:
                    raise RuntimeError(f"Target exited during startup ({process.returncode})")
                try:
                    with connect(port):
                        break
                except (TimeoutError, ConnectionRefusedError):
                    time.sleep(0.05)
            else:
                raise TimeoutError("Target did not start")
            yield port
        finally:
            if process.poll() is None:
                process.terminate()
                process.wait(timeout=5)


def reject_hello(port, qid, controller):
    with connect(port) as sock:
        sock.sendall(struct.pack("<5H22x", 0, qid, 16, 15, controller))
        require_disconnect(sock)


def require_disconnect(sock):
    try:
        assert not sock.recv(1), "Expected the connection to close"
    except (ConnectionResetError, ConnectionAbortedError):
        pass


def enable(admin):
    cap, _ = admin.command(0x7f, 4, 1)
    assert cap & (1 << 37), hex(cap)
    admin.command(0x7f, 0, 0x14 << 32, 0x460001)
    status, _ = admin.command(0x7f, 4, 0x1c << 32)
    assert status & 1, status


def namespace_uuid(admin):
    _, data = admin.command(6, 1, 0, read=4096)
    assert struct.unpack_from("<Q", data)[0] == IMAGE_SIZE // 512
    _, descriptors = admin.command(6, 1, 3, read=4096)
    assert descriptors[:2] == bytes((3, 16)) and descriptors[4:20] != bytes(16)
    return descriptors[4:20]


def exercise(exe, first, other, reference, idle):
    marker = bytes(range(256)) * 2
    with peer(exe, first) as port:
        reject_hello(port, 1, 1)
        with connect(port) as admin_sock:
            admin = Queue(admin_sock, 0, 0)
            reject_hello(port, 0, 0)
            enable(admin)
            reject_hello(port, 1, admin.id)
            result, _ = admin.command(9, 0, 7 | (0xffffffff << 32))
            assert result == 0, result
            reject_hello(port, 2, admin.id)
            original_uuid = namespace_uuid(admin)
            with connect(port) as io_sock:
                io_queue = Queue(io_sock, 1, admin.id)
                reject_hello(port, 1, admin.id)
                time.sleep(idle)
                admin.command(0x18, 0)
                io_queue.command(1, 1, LBA, 1 << 30, data=marker)
                assert io_queue.command(2, 1, LBA, read=512)[1] == marker
                with first.open("rb") as file:
                    file.seek((LBA - 1) * 512)
                    assert file.read(1536) == bytes(512) + marker + bytes(512)
            require_disconnect(admin_sock)
        with connect(port) as sock:
            assert namespace_uuid(Queue(sock, 0, 0)) == original_uuid

    with peer(exe, first) as port, connect(port) as sock:
        admin = Queue(sock, 0, 0)
        enable(admin)
        admin.command(9, 0, 7)
        assert namespace_uuid(admin) == original_uuid
        with connect(port) as io_sock:
            assert Queue(io_sock, 1, admin.id).command(2, 1, LBA, read=512)[1] == marker

    with peer(exe, other) as port, connect(port) as sock:
        assert namespace_uuid(Queue(sock, 0, 0)) != original_uuid

    with peer(exe, first) as port, connect(port) as sock:
        check_discovery(sock)
        print("PASS discovery feature scope, change notification mask and keep-alive timer")

    if reference:
        with peer(reference, first) as port, connect(port) as sock:
            admin = Queue(sock, 0, 0)
            enable(admin)
            assert namespace_uuid(admin) == original_uuid, "Rust and C++ reported different UUIDs"
    print("PASS high LBA, persisted FUA, disk identity and controller ownership")


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("binary", type=Path)
    parser.add_argument("--compare", type=Path, help="reference C++ F5 executable")
    parser.add_argument("--idle", type=float, default=0)
    args = parser.parse_args()
    with TemporaryDirectory(prefix="f5-rust-") as tmp:
        first, other = Path(tmp) / "first.img", Path(tmp) / "other.img"
        for image in first, other:
            create_sparse_image(image)
        exercise(
            args.binary.resolve(strict=True), first, other,
            args.compare.resolve(strict=True) if args.compare else None, args.idle,
        )
