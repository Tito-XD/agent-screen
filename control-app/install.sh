#!/bin/zsh
set -euo pipefail
cd -- "$(dirname -- "$0")"
task_destination="$HOME/Applications/Agent Screen.app"
task_backend_root="${AGENT_SCREEN_BACKEND_ROOT:-$HOME/Library/Application Support/Agent Screen}"
[[ -x "$task_backend_root/agent-screen" ]] || { print -u2 '请先运行 rust-backend/install.sh'; exit 1; }
AGENT_SCREEN_BACKEND_ROOT="$task_backend_root" zsh ./build.sh "$task_destination"
/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister -f "$task_destination"
print -r -- "$task_destination"
