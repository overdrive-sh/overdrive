#!/usr/bin/env bash
# Minimal spike-only patches applied to the COPY ($1 = ws dir) to push compilation past
# first-order errors and see what lies behind them. Each line records one hole madsim-tokio leaves.
set -eu
WS="$1"
# round 1: madsim-tokio has no net::unix::pipe and no time::timeout_at
sed -i 's|^use tokio::net::unix::pipe::Receiver;|use tokio::io::DuplexStream as Receiver; // SPIKE-PATCH|' "$WS/crates/overdrive-host/src/vmm.rs"
sed -i 's|tokio::time::timeout_at(deadline, &mut reaper)|tokio::time::timeout(std::time::Duration::from_secs(1), \&mut reaper) /* SPIKE-PATCH */|' "$WS/crates/overdrive-host/src/volume_backing.rs"
