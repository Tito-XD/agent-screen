#!/bin/zsh
set -e
cd -- "$(dirname -- "$0")"
exec "$HOME/Library/Application Support/Agent Screen/agent-screen" start
