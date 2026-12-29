#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
MAGIC_BIN="${MAGIC_BIN:-$ROOT/target/release/magic}"
WORK="$(mktemp -d "${TMPDIR:-/tmp}/magic_http_regression.XXXXXX")"
server_pid=

cleanup() {
    local status=$?
    if [[ -n "$server_pid" ]]; then
        kill -TERM "$server_pid" 2>/dev/null || true
        for ((i = 0; i < 50; i++)); do
            kill -0 "$server_pid" 2>/dev/null || break
            sleep 0.1
        done
        kill -KILL "$server_pid" 2>/dev/null || true
        wait "$server_pid" 2>/dev/null || true
    fi
    if (( status != 0 )) && [[ -s "$WORK/server.log" ]]; then
        cat "$WORK/server.log" >&2
    fi
    rm -rf "$WORK"
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM

cd "$ROOT"
"$MAGIC_BIN" build --release fuzz/http_regression_server.mg -o "$WORK/server"
clang -O2 -Wall -Wextra -pthread fuzz/http_regression.c -o "$WORK/http_regression"

mkfifo "$WORK/ready"
exec {ready_fd}<>"$WORK/ready"
HTTP_TEST_LISTEN_ADDR=127.0.0.1:0 stdbuf -oL "$WORK/server" >&"$ready_fd" 2>"$WORK/server.log" {ready_fd}>&- &
server_pid=$!
if ! IFS= read -r -t 10 ready <&"$ready_fd" || [[ ! "$ready" =~ ^READY:([0-9]+)$ ]]; then
    printf 'HTTP test server did not announce a port: %s\n' "${ready:-<no output>}" >&2
    exit 1
fi
port=${BASH_REMATCH[1]}

"$WORK/http_regression" "$port" "$server_pid"
if wait "$server_pid"; then
    server_pid=
else
    status=$?
    server_pid=
    printf 'HTTP test server exited with status %d\n' "$status" >&2
    exit "$status"
fi
exec {ready_fd}>&-
printf '%s\n' HTTP_REGRESSION_PASSED
