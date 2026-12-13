#!/usr/bin/env bash
# Runs a command against a freshly started mock-elmosanat, then stops the mock.
#
#   scripts/with-mock.sh [mock args...] -- command [args...]
#   scripts/with-mock.sh --mode replay --fixtures fixtures/elmosanat-html -- cargo test ...
#
# The command gets ELMO_BASE_URL. Port: $MOCK_PORT (default 8787).
set -euo pipefail

port="${MOCK_PORT:-8787}"
mock_args=()
while [[ $# -gt 0 && "$1" != "--" ]]; do
  mock_args+=("$1")
  shift
done
[[ "${1:-}" == "--" ]] || { echo "usage: $0 [mock args...] -- command..." >&2; exit 2; }
shift

if (exec 3<>"/dev/tcp/127.0.0.1/$port") 2>/dev/null; then
  echo "port $port is taken (a mock already running?); stop it or set MOCK_PORT" >&2
  exit 1
fi

cargo build --quiet -p mock-elmosanat
target_dir="$(cargo metadata --format-version 1 --no-deps | sed -n 's/.*"target_directory":"\([^"]*\)".*/\1/p')"
"$target_dir/debug/mock-elmosanat" --port "$port" "${mock_args[@]}" &
mock=$!
trap 'kill "$mock" 2>/dev/null || true' EXIT

for _ in $(seq 1 100); do
  if (exec 3<>"/dev/tcp/127.0.0.1/$port") 2>/dev/null; then
    break
  fi
  kill -0 "$mock" 2>/dev/null || { echo "mock-elmosanat exited" >&2; exit 1; }
  sleep 0.1
done

ELMO_BASE_URL="http://127.0.0.1:$port" "$@"
