#!/usr/bin/env python3
# SPDX-FileCopyrightText: 2026 Dingtaiqi
# SPDX-License-Identifier: Apache-2.0
"""Count NVMe/TCP headers visible at TCP payload boundaries in an Ethernet pcap."""

import argparse
from collections import Counter, defaultdict, deque
import gzip
from ipaddress import IPv4Address
import json
from pathlib import Path
import struct


def frames(path):
    byte_orders = {
        b"\xd4\xc3\xb2\xa1": "<", b"\x4d\x3c\xb2\xa1": "<",
        b"\xa1\xb2\xc3\xd4": ">", b"\xa1\xb2\x3c\x4d": ">",
    }
    open_capture = gzip.open if path.suffix == ".gz" else open
    with open_capture(path, "rb") as capture:
        header = capture.read(24)
        endian = byte_orders.get(header[:4])
        if len(header) != 24 or endian is None:
            raise ValueError("Use an Ethernet pcap capture from tcpdump.")
        snapshot, link_type = struct.unpack_from(endian + "II", header, 16)
        if (link_type & 0xFFFF) != 1:
            raise ValueError("Use an Ethernet pcap capture from tcpdump.")
        while record := capture.read(16):
            if len(record) != 16:
                raise ValueError("Truncated pcap record header.")
            _, _, captured, original = struct.unpack(endian + "4I", record)
            if captured > min(snapshot, original, 16 * 1024 * 1024):
                raise ValueError("Invalid pcap frame size.")
            frame = capture.read(captured)
            if len(frame) != captured:
                raise ValueError("Truncated pcap frame.")
            yield frame


def nvmetcp_payload(frame, client, target, port):
    if len(frame) < 54 or frame[12:14] != b"\x08\x00" or frame[23] != 6:
        return None
    ip_header = (frame[14] & 15) * 4
    tcp = 14 + ip_header
    if ip_header < 20 or len(frame) < tcp + 20 or frame[20:22] not in (b"\x00\x00", b"\x40\x00"):
        return None
    source, dest = frame[26:30], frame[30:34]
    sport, dport, seq = struct.unpack_from("!HHI", frame, tcp)
    sending = source == client and dest == target and dport == port
    receiving = source == target and dest == client and sport == port
    start = tcp + (frame[tcp + 12] >> 4) * 4
    ip_bytes, = struct.unpack_from("!H", frame, 16)
    end = min(len(frame), 14 + ip_bytes) if ip_bytes else len(frame)
    if start < tcp + 20 or end <= start or not (sending or receiving):
        return None
    return (sport, dport, seq), sending, memoryview(frame)[start:end]


def observe_payload(payload, sending, logical_block_bytes, counts):
    capsules = 0
    completions = 0
    while len(payload) >= 24:
        kind, flags, hlen, pdo, plen = struct.unpack_from("<4BI", payload)
        if not hlen <= plen <= 1024 * 1024 + 128:
            break
        if sending and kind == 4 and hlen == 72 and len(payload) >= hlen:
            opcode = payload[8]
            sgl_type = payload[47]
            inline = pdo >= hlen and pdo < plen and sgl_type == 0x01
            transport = pdo == 0 and plen == hlen and sgl_type == 0x5A
            if opcode == 0 and transport:
                nsid, = struct.unpack_from("<I", payload, 12)
                if nsid == 0:
                    break
                counts["flush_namespace"][nsid] += 1
            elif opcode not in (1, 2) or not (inline or transport):
                break
            capsules += 1
            if opcode == 1:
                cdw12, = struct.unpack_from("<I", payload, 56)
                command_bytes = ((cdw12 & 0xFFFF) + 1) * logical_block_bytes
                counts["write_command_bytes"][command_bytes] += 1
                if cdw12 & (1 << 30):
                    counts["write_fua_command_bytes"][command_bytes] += 1
                if inline:
                    counts["inline_write_bytes"][plen - pdo] += 1
        elif sending and kind == 6 and hlen == 24 and pdo >= hlen:
            length, = struct.unpack_from("<I", payload, 16)
            if not length or plen != pdo + length:
                break
            counts["host_data_pdu_bytes"][length] += 1
        elif not sending and kind == 5 and flags == 0 and hlen == plen == 24 and pdo == 0:
            completions += 1
        elif not sending and kind == 9 and hlen == plen == 24 and pdo == 0:
            length, = struct.unpack_from("<I", payload, 16)
            if not length:
                break
            counts["r2t_grant_bytes"][length] += 1
        else:
            break
        payload = payload[plen:]
    if capsules:
        counts["command_capsules_per_tcp_payload"][capsules] += 1
    if completions:
        counts["completion_capsules_per_tcp_payload"][completions] += 1


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("pcap", type=Path)
    parser.add_argument("--client", type=IPv4Address, required=True)
    parser.add_argument("--target", type=IPv4Address, required=True)
    parser.add_argument("--port", type=int, default=4420)
    parser.add_argument("--sector-bytes", type=int, choices=(512, 4096), default=4096)
    options = parser.parse_args()
    if not 0 < options.port <= 65535:
        parser.error("port must be between 1 and 65535")
    counts = defaultdict(Counter)
    recent = deque(maxlen=65536)
    seen = set()
    for frame in frames(options.pcap):
        decoded = nvmetcp_payload(frame, options.client.packed, options.target.packed, options.port)
        if decoded is None:
            continue
        key, sending, payload = decoded
        if key in seen:
            continue
        if len(recent) == recent.maxlen:
            seen.remove(recent[0])
        recent.append(key)
        seen.add(key)
        observe_payload(payload, sending, options.sector_bytes, counts)
    print(json.dumps(counts, indent=2, sort_keys=True))


if __name__ == "__main__":
    main()
