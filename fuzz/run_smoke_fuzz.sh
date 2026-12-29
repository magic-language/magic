#!/usr/bin/env bash
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
MAGIC_BIN="${MAGIC_BIN:-$ROOT/target/release/magic}"
WORK="$(mktemp -d "${TMPDIR:-/tmp}/mg_fuzz.XXXXXX")"
trap 'rm -rf "$WORK"' EXIT

timeout 30 "$MAGIC_BIN" build --release "$ROOT/fuzz/fuzz_json.mg" -o "$WORK/fuzz_json_rel"
timeout 15 "$WORK/fuzz_json_rel" | grep -q "FUZZ_JSON_OK"

timeout 40 env MAGIC_CC_FLAGS="-fsanitize=address,undefined -fno-omit-frame-pointer -g" "$MAGIC_BIN" build "$ROOT/fuzz/fuzz_json.mg" -o "$WORK/fuzz_json_asan"
timeout 20 env ASAN_OPTIONS="detect_leaks=1:halt_on_error=1:exitcode=99" "$WORK/fuzz_json_asan" | grep -q "FUZZ_JSON_OK"

clang -O1 -g -DFUZZ_STANDALONE -fsanitize=address,undefined -fno-omit-frame-pointer "$ROOT/fuzz/fuzz_http_parser.c" -lpthread -o "$WORK/fuzz_http_asan"
timeout 20 env ASAN_OPTIONS="detect_leaks=1:halt_on_error=1:exitcode=99" "$WORK/fuzz_http_asan" 5000

MAGIC_BIN="$MAGIC_BIN" FUZZ_ITERS=200 bash "$ROOT/fuzz/fuzz_compiler_smoke.sh"
echo "ALL_FUZZ_TARGETS_OK"
