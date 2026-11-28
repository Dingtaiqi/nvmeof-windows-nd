#!/usr/bin/env python3
# SPDX-FileCopyrightText: 2026 Dingtaiqi
# SPDX-License-Identifier: Apache-2.0
"""Compare matched sequential scratch workloads measured by fio or DiskSpd."""

import argparse
import csv
import itertools
import json
from pathlib import Path
from statistics import median
import sys
import xml.etree.ElementTree as ET

MIB = 1024 * 1024


def fio_sample(folder, operation, case):
    path = folder / f"fio-{case}.json"
    job, = json.loads(path.read_text(encoding="utf-8"))["jobs"]
    if job["error"]:
        raise ValueError(f"fio error {job['error']} in {path}")
    _, block, depth = case.split("-")
    options = job["job options"]
    expected = {"rw": operation, "bs": block, "iodepth": depth[2:], "direct": "1"}
    if any(str(options.get(name, "")).lower() != value for name, value in expected.items()):
        raise ValueError(f"fio workload differs from the result filename in {path}")
    result = job[operation]
    rate = result["bw_bytes"] / MIB
    tail = result["lat_ns"]["percentile"]["99.000000"] / 1000
    jobs = int(options.get("numjobs", 1))
    return rate, result["iops"], tail, jobs


def diskspd_sample(folder, operation, case):
    path = folder / f"diskspd-{case}.xml"
    span, = ET.parse(path).findall("TimeSpan")
    target, = span.findall("Thread/Target")
    seconds = float(span.findtext("TestTimeSeconds"))
    prefix = operation.capitalize()
    rate = int(target.findtext(f"{prefix}Bytes")) / (seconds * MIB)
    iops = int(target.findtext(f"{prefix}Count")) / seconds
    for bucket in span.findall("Latency/Bucket"):
        if float(bucket.findtext("Percentile")) == 99:
            tail = float(bucket.findtext(f"{prefix}Milliseconds")) * 1000
            return rate, iops, tail, 1
    raise ValueError(f"Missing p99 latency in {path}")


def median_sample(read_sample, folders, operation, case):
    samples = [read_sample(folder, operation, case) for folder in folders]
    if any(value <= 0 for sample in samples for value in sample[:3]):
        raise ValueError(f"Expected nonzero throughput and latency for {case}")
    if len({sample[3] for sample in samples}) != 1:
        raise ValueError(f"Incompatible job counts for {case}")
    return tuple(map(median, zip(*samples)))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--linux", action="append", type=Path, required=True)
    parser.add_argument("--windows", action="append", type=Path, required=True)
    parser.add_argument("--windows-fio", action="store_true",
                        help="use Windows fio JSON instead of DiskSpd XML")
    parser.add_argument("--block-size", action="append", choices=("4k", "64k", "1m"),
                        help="compare only the selected block size, repeat for several")
    parser.add_argument("--operation", action="append", choices=("read", "write"),
                        help="compare only the selected operation, repeat for both")
    parser.add_argument("--queue-depth", action="append", type=int, choices=(1, 8, 32),
                        help="compare only the selected depth, repeat for several")
    options = parser.parse_args()
    read_windows = fio_sample if options.windows_fio else diskspd_sample
    rows = []
    for operation, block, depth in itertools.product(
        options.operation or ("read", "write"),
        options.block_size or ("4k", "64k", "1m"),
        options.queue_depth or (1, 8, 32),
    ):
        case = f"{operation}-{block}-qd{depth}"
        linux, linux_iops, linux_us, jobs = median_sample(fio_sample, options.linux, operation, case)
        windows, windows_iops, windows_us, windows_jobs = median_sample(
            read_windows, options.windows, operation, case
        )
        if jobs != windows_jobs:
            raise ValueError(f"Linux and Windows must use the same job count for {case}")
        rows.append((
            operation, block, depth, f"{linux:.2f}", f"{windows:.2f}",
            f"{100 * windows / linux:.1f}", f"{linux_iops:.1f}", f"{windows_iops:.1f}",
            f"{linux_us:.1f}", f"{windows_us:.1f}", f"{windows_us / linux_us:.2f}", int(jobs),
        ))
    writer = csv.writer(sys.stdout, lineterminator="\n")
    writer.writerow((
        "operation", "block_size", "queue_depth", "linux_MiB_s", "windows_MiB_s",
        "windows_percent_linux", "linux_iops", "windows_iops", "linux_p99_us",
        "windows_p99_us", "windows_p99_ratio", "jobs",
    ))
    writer.writerows(rows)


if __name__ == "__main__":
    main()
