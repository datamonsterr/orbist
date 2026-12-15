#!/usr/bin/env bash
set -euo pipefail

TS_PID=""
cleanup() {
    if [[ -n "${TS_PID}" ]] && kill -0 "${TS_PID}" 2>/dev/null; then
        tailscale down >/dev/null 2>&1 || true
        kill "${TS_PID}" 2>/dev/null || true
    fi
    exit 0
}
trap cleanup TERM INT

if [[ -n "${TS_AUTHKEY:-}" ]]; then
    TUN_FLAG="--tun=userspace-networking"
    if [[ -c /dev/net/tun ]]; then
        TUN_FLAG=""
    fi
    # Start tailscaled with ephemeral in-memory state; never log TS_AUTHKEY.
    tailscaled ${TUN_FLAG} --state=mem: --socket=/var/run/tailscale/tailscaled.sock >/var/log/tailscaled.log 2>&1 &
    TS_PID=$!
    for _ in $(seq 1 30); do
        if [[ -S /var/run/tailscale/tailscaled.sock ]]; then
            break
        fi
        sleep 0.2
    done
    tailscale --socket=/var/run/tailscale/tailscaled.sock up \
        --authkey="${TS_AUTHKEY}" \
        --hostname="${HOSTNAME:-orbist-test}" \
        --accept-dns=false \
        --ssh=false >/var/log/tailscale-up.log 2>&1 || true
    unset TS_AUTHKEY
fi

exec sleep infinity &
SLEEP_PID=$!
wait "${SLEEP_PID}"
