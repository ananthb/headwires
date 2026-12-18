#!/usr/bin/env bash
# Compile the Elm frontend to public/app.js.
#
# Runs in two environments:
#   - local dev / Nix devShell, where `elm` is on PATH
#   - Cloudflare Workers Builds, where `elm` comes from node_modules/.bin/elm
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
  - ./node_modules/.bin/elm (provided by `npm ci`)

Run `npm ci` or install elm 0.19.2 on PATH.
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
"$ELM" make src/Main.elm "${FLAGS[@]}" --output=../public/app.js

cd ..
echo "built public/app.js ($(wc -c < public/app.js) bytes)"
