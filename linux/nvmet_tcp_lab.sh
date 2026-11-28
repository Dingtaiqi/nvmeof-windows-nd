#!/bin/bash
# SPDX-FileCopyrightText: 2026 Dingtaiqi
# SPDX-License-Identifier: Apache-2.0
# A disposable NVMe/TCP target for an isolated benchmark bridge.
# Usage: nvmet_tcp_lab.sh start <local IPv4> | stop
# Do not point production hosts at this namespace. Its only backing store is a
# temporary 512 MiB file on /run, and the target permits unauthenticated hosts.

set -euo pipefail
umask 077

nqn=nqn.2026-11.dev.ree:nvmetcp-perf
config=/sys/kernel/config/nvmet
port="$config/ports/97"
subsystem="$config/subsystems/$nqn"
namespace="$subsystem/namespaces/1"
link="$port/subsystems/$nqn"
scratch=/run/nvmetcp-perf
backing="$scratch/namespace.img"

cleanup() {
    if [[ -L "$link" ]]; then unlink "$link"; fi
    if [[ -d "$port" ]]; then rmdir "$port"; fi
    if [[ -d "$namespace" ]]; then
        printf '0\n' >"$namespace/enable"
        rmdir "$namespace"
    fi
    if [[ -d "$subsystem" ]]; then rmdir "$subsystem"; fi
    if [[ -f "$backing" ]]; then rm -- "$backing"; fi
    if [[ -d "$scratch" ]]; then rmdir "$scratch"; fi
}

if [[ $EUID != 0 ]]; then
    echo "Run as root on a dedicated benchmark target." >&2
    exit 1
fi

if [[ "$#" == 1 && "$1" == stop ]]; then
    if [[ ! -f "$backing" || ! -d "$namespace" || "$(cat "$namespace/device_path")" != "$backing" ]]; then
        echo "No matching benchmark namespace is registered." >&2
        exit 1
    fi
    cleanup
    exit 0
fi

if [[ "$#" != 2 || "$1" != start ]]; then
    echo "Usage: $0 start <local IPv4> | stop" >&2
    exit 2
fi

address=$2
if ! ip -4 -o address show scope global | awk '{split($4, address, "/"); print address[1]}' | grep -Fxq "$address"; then
    echo "The target address must belong to this host." >&2
    exit 2
fi
if [[ "$(findmnt --noheadings --output FSTYPE --target /run)" != tmpfs ]]; then
    echo "/run must be a tmpfs for this benchmark." >&2
    exit 2
fi

modprobe nvmet-tcp
if ! mountpoint -q /sys/kernel/config; then mount -t configfs configfs /sys/kernel/config; fi
if [[ -e "$port" || -e "$subsystem" || -e "$scratch" ]]; then
    echo "Benchmark target configuration already exists." >&2
    exit 1
fi

mkdir "$scratch"
trap cleanup EXIT
truncate -s 512M "$backing"
mkdir "$subsystem"
printf '1\n' >"$subsystem/attr_allow_any_host"
mkdir "$namespace"
printf '%s\n' "$backing" >"$namespace/device_path"
printf '1\n' >"$namespace/enable"
mkdir "$port"
printf 'tcp\n' >"$port/addr_trtype"
printf 'ipv4\n' >"$port/addr_adrfam"
printf '%s\n' "$address" >"$port/addr_traddr"
printf '4420\n' >"$port/addr_trsvcid"
ln -s "$subsystem" "$link"
trap - EXIT
printf '%s at %s:4420, backing %s\n' "$nqn" "$address" "$backing"
