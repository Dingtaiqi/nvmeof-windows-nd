#!/bin/bash
# SPDX-FileCopyrightText: 2026 Dingtaiqi
# SPDX-License-Identifier: Apache-2.0
# Run against the disposable namespace created by nvmet_tcp_lab.sh.

set -euo pipefail
shopt -s nullglob

if [[ $# -lt 3 || $# -gt 4 || ! "$3" =~ ^[1-9][0-9]*$ || ! "${4:-1}" =~ ^[1248]$ ]]; then
    echo "Usage: sudo $0 target-ip result-directory seconds-per-case [jobs: 1|2|4|8]" >&2
    exit 2
fi
target=$1
output=$2
duration=$3
jobs=${4:-1}
span_mib=$((512 / jobs))
nqn=nqn.2026-11.dev.ree:nvmetcp-perf

find_controller() {
    local found=() path
    for path in /sys/class/nvme/nvme*; do
        if [[ -r "$path/subsysnqn" && "$(cat "$path/subsysnqn")" == "$nqn" ]]; then
            found+=("$path")
        fi
    done
    if [[ ${#found[@]} == 1 ]]; then printf '%s\n' "${found[0]}"; fi
}

for path in /sys/class/nvme/nvme*; do
    if [[ -r "$path/subsysnqn" && "$(cat "$path/subsysnqn")" == "$nqn" ]]; then
        echo "Disconnect the existing benchmark controller before starting." >&2
        exit 2
    fi
done
mkdir -- "$output"
modprobe nvme-tcp
nvme connect -t tcp -a "$target" -s 4420 -n "$nqn" -i 2 -Q 64
trap 'nvme disconnect -n "$nqn" >/dev/null' EXIT
udevadm settle
ctrl=$(find_controller)
if [[ -z "$ctrl" || "$(cat "$ctrl/transport")" != tcp ]]; then
    echo "The benchmark TCP controller is missing." >&2
    exit 1
fi
address=$(cat "$ctrl/address")
if [[ ",$address," != *",traddr=$target,"* || ",$address," != *",trsvcid=4420,"* ]]; then
    echo "The controller address differs from the benchmark target." >&2
    exit 1
fi
disk="/dev/${ctrl##*/}n1"
if [[ ! -b "$disk" || "$(blockdev --getsize64 "$disk")" != 536870912 ||
      "$(lsblk -nr -o TYPE "$disk")" != disk || -n "$(lsblk -nr -o MOUNTPOINTS "$disk")" ]]; then
    echo "Expected an unpartitioned, unmounted 512 MiB scratch namespace." >&2
    exit 1
fi

nvme id-ctrl -o json "/dev/${ctrl##*/}" >"$output/nvme-id-ctrl.json"
nvme id-ns -o json "$disk" >"$output/nvme-id-ns.json"
uname -a >"$output/kernel.txt"
fio --version >"$output/fio-version.txt"
for pattern in read write; do
    for block in 4k 64k 1m; do
        for depth in 1 8 32; do
            fio --name=nvmetcp --filename="$disk" --ioengine=io_uring --direct=1 \
                --rw="$pattern" --bs="$block" --iodepth="$depth" --numjobs="$jobs" \
                --size="${span_mib}M" --offset_increment="${span_mib}M" --group_reporting=1 \
                --runtime="$duration" --ramp_time=2 --time_based=1 \
                --lat_percentiles=1 --output-format=json \
                --output="$output/fio-$pattern-$block-qd$depth.json"
        done
    done
done
fio --name=nvme-data-verify --filename="$disk" --ioengine=io_uring --direct=1 \
    --rw=write --bs=64k --iodepth=8 --size=32M --verify=crc32c --do_verify=1 \
    --verify_fatal=1 --output-format=json --output="$output/fio-verify.json"
