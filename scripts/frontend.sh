#!/bin/sh
set -eu

node_binary="${DUME_NODE:-}"
if [ -z "$node_binary" ]; then
  if command -v node >/dev/null 2>&1; then
    node_binary="$(command -v node)"
  else
    node_binary="$HOME/.cache/codex-runtimes/codex-primary-runtime/dependencies/node/bin/node"
  fi
fi

if [ ! -x "$node_binary" ]; then
  echo "DUM-E frontend requires Node.js. Set DUME_NODE to the node executable path." >&2
  exit 127
fi

case "${1:-}" in
  dev)
    exec "$node_binary" node_modules/vite/bin/vite.js
    ;;
  *)
    echo "Usage: sh scripts/frontend.sh dev" >&2
    exit 2
    ;;
esac
