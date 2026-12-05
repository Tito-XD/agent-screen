#!/bin/zsh
set -euo pipefail
cd -- "${0:h}"
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-/tmp/agent-screen-rust-target}"
"${CARGO:-$HOME/.cargo/bin/cargo}" build --locked --release -j 2
print -r -- "$CARGO_TARGET_DIR/release/agent-screen"
