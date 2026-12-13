#!/usr/bin/env bash
set -euo pipefail
ROOT="$(cd "$(dirname "$0")" && pwd)"
export PATH="$HOME/.cargo/bin:$PATH"
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-/tmp/agent-screen-rust-target}"
cargo build --release --locked --manifest-path "$ROOT/../rust-backend/Cargo.toml" --bin agent-screen
mkdir -p "$ROOT/.local"
"$CARGO_TARGET_DIR/release/agent-screen" android-bridge --bind 127.0.0.1:18404 --token-file "$ROOT/.local/bridge-token" &
BRIDGE_PID=$!
trap 'kill "$BRIDGE_PID" 2>/dev/null || true; wait "$BRIDGE_PID" 2>/dev/null || true' EXIT INT TERM
ready=false
for attempt in {1..50}; do
  kill -0 "$BRIDGE_PID" 2>/dev/null || { wait "$BRIDGE_PID"; exit 1; }
  if curl -fsS --max-time 1 http://127.0.0.1:18404/health >/dev/null; then ready=true; break; fi
  sleep 0.2
done
[[ "$ready" == true ]] || { echo 'Bridge did not become ready' >&2; exit 1; }
python3 "$ROOT/connect-usb.py" --install "$@"
printf '%s\n' 'Agent Screen connected. Ctrl-C stops this Android bridge.'
wait "$BRIDGE_PID"
