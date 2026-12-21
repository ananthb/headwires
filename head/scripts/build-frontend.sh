#!/usr/bin/env bash
# Compile the Elm HEAD web app to src/http/app.js.
set -euo pipefail

cd "$(dirname "$0")/.."

if command -v elm >/dev/null 2>&1; then
    ELM=elm
elif [ -x node_modules/.bin/elm ]; then
    ELM="$PWD/node_modules/.bin/elm"
else
    cat >&2 <<'MSG'
build-frontend.sh: no Elm compiler found.

Looked for:
  - `elm` on PATH
  - ./node_modules/.bin/elm

Install elm 0.19.2 on PATH or run inside the Nix dev shell.
MSG
    exit 1
fi

MODE="${1:-optimize}"
case "$MODE" in
    optimize) FLAGS=(--optimize) ;;
    dev)      FLAGS=() ;;
    *) echo "usage: $0 [optimize|dev]" >&2; exit 2 ;;
esac

cd frontend
"$ELM" make src/Main.elm "${FLAGS[@]}" --output=../src/http/app.js

cd ..
echo "built src/http/app.js ($(wc -c < src/http/app.js) bytes)"
