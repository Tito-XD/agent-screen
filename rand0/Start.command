#!/bin/zsh
set -eu
cd "${0:A:h}"
export PATH="$HOME/.local/bin:/opt/homebrew/bin:$PATH"
saved=""
if [[ -r ../state/rand0/ip ]]; then
    saved="$(<../state/rand0/ip)"
fi
read -r "address?Rand/0 IP${saved:+ [$saved]} > "
address="${address:-$saved}"
if [[ -x ../build/rand0-venv/bin/python ]]; then
    exec ../build/rand0-venv/bin/python -B display.py "$address"
fi
exec uv run --script display.py "$address"
