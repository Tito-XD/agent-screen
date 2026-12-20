#!/bin/zsh
set -eu
cd "${0:A:h}"
if [[ -e ../state/rand0/display.lock ]]; then
    touch ../state/rand0/stop
fi
