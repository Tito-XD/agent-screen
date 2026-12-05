#!/bin/zsh
set -euo pipefail
cd -- "${0:h}"
task_source="${PWD:h}"
task_root="${AGENT_SCREEN_ROOT:-$HOME/Library/Application Support/Agent Screen}"
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-/tmp/agent-screen-rust-target}"
zsh ./build.sh
AGENT_SCREEN_ROOT="$task_root" "$CARGO_TARGET_DIR/release/agent-screen" install "$task_source" "${1:-install}"
