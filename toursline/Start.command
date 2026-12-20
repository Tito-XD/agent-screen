#!/bin/zsh
set -eu
cd "${0:A:h}"
app="${PWD:h}/build/toursline/Agent Screen Lite.app"
if [[ ! -x "$app/Contents/MacOS/ScreenLite" ]]; then
  echo '未找到本地应用。请先按 README.md 构建。'
  exit 1
fi
/usr/bin/open "$app"
