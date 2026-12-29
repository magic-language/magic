#!/usr/bin/env bash
set -uo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
MAGIC_BIN="${MAGIC_BIN:-$ROOT/target/release/magic}"
ITERS="${FUZZ_ITERS:-240}"
WORK="$(mktemp -d "${TMPDIR:-/tmp}/mg_csmoke.XXXXXX")"
trap 'rm -rf "$WORK"' EXIT

if [ ! -x "$MAGIC_BIN" ]; then
  echo "fuzz_compiler_smoke: missing magic binary at $MAGIC_BIN" >&2
  exit 2
fi

STATE=88172645463325252
RV=0
rnd() {
  STATE=$(( (STATE * 6364136223846793005 + 1442695040888963407) & 9223372036854775807 ))
  RV=$(( (STATE >> 17) & 0x7fffffff ))
  STATE=$(( (STATE ^ (RV + 0x9e3779b9)) & 9223372036854775807 ))
}

SEEDS=(
'fn main() { print("ok") }'
'fn add(a: i64, b: i64) -> i64 { return a + b }\nfn main() { print(add(1, 2)) }'
'struct P { x: i64, y: i64 }\nfn main() { let p = P { x: 1, y: 2 }\nprint(p.x) }'
'enum E { A, B(i64) }\nfn main() { let e = E.A\nprint(e) }'
'fn main() { let xs = [1, 2, 3]\nfor x in xs { print(x) } }'
'fn main() { let m = "a"\nprint(m) }'
'fn main() { let f = f"v={1}"\nprint(f) }'
'fn rec(n: i64) -> i64 { if n <= 1 { return 1 }\nreturn n * rec(n - 1) }\nfn main() { print(rec(3)) }'
'fn pure(x: i64) -> i64 proves { return x }\nfn main() { print(pure(0)) }'
'fn main() needs { io } { print("io") }'
'fn main() { let o: Option<i64> = None\nprint(o) }'
'fn main() { let r: Result<i64, str> = Ok(1)\nprint(r) }'
'import std/json as json\nfn main() { print(json.valid("{}")) }'
)

MUTATORS=(trunc mid_nest fstring types ident bytes dup tail)
NACT=${#MUTATORS[@]}

pass=0
fail=0
declare -A seen_kinds=()

for ((i = 0; i < ITERS; i++)); do
  rnd; si=$(( RV % ${#SEEDS[@]} ))
  body="${SEEDS[$si]}"
  rnd; mi=$(( RV % NACT ))
  kind="${MUTATORS[$mi]}"
  case "$kind" in
    trunc)
      rnd; n=$(( RV % 48 + 1 ))
      body="${body:0:n}"
      ;;
    mid_nest)
      rnd; d=$(( RV % 140 + 8 ))
      open=""
      close=""
      for ((k = 0; k < d; k++)); do open="${open}{"; close="${close}}"; done
      body="fn main() { let v = ${open}1${close}\nprint(v) }"
      ;;
    fstring)
      body="fn main() { let n = 1\nlet s = f\"{${body:0:24}\"\nprint(s) }"
      ;;
    types)
      bad=("Map<" "Table<" "Idx<" "Option<Option<" "Result<str," "Vec<" "u7654321" "i999999999999999999999" "fn(i64" "&[u8" "Pool<" "Chan<")
      rnd; b="${bad[$(( RV % ${#bad[@]} ))]}"
      body="fn f(x: ${b}) -> ${b} { return x }\nfn main() { print(1) }"
      ;;
    ident)
      rnd; n=$(( RV % 4000 + 200 ))
      ident="a$(printf 'b%.0s' $(seq 1 12))"
      while [ ${#ident} -lt "$n" ]; do ident="${ident}x"; done
      body="fn ${ident}() -> i64 { return 1 }\nfn main() { print(${ident}()) }"
      ;;
    bytes)
      rnd; body="fn main() { let s = \"\\u00$(printf '%02x' $(( RV % 256 )))xsZZ\"\nprint(s) }"
      ;;
    dup)
      body="${body}\n${body}"
      ;;
    tail)
      frag=("}" "{" ")" "(" "\"" "'" ";" "," "=>" "::" "let" "if" "proves" "@@" "##" $'\x01' )
      rnd; body="${body}${frag[$(( RV % ${#frag[@]} ))]}"
      ;;
  esac

  f="$WORK/m_${i}.mg"
  printf '%b\n' "$body" > "$f"
  out="$("$MAGIC_BIN" check "$f" 2>&1)"
  rc=$?
  seen_kinds["$kind"]=$(( ${seen_kinds["$kind"]:-0} + 1 ))
  if [ "$rc" -eq 0 ] || [ "$rc" -eq 1 ]; then
    if printf '%s' "$out" | grep -q "panicked at"; then
      fail=$(( fail + 1 ))
      echo "PANIC kind=$kind rc=$rc file=$f" >&2
      printf '%s\n' "$out" | head -5 >&2
    else
      pass=$(( pass + 1 ))
    fi
  else
    fail=$(( fail + 1 ))
    echo "BAD_EXIT kind=$kind rc=$rc file=$f" >&2
    printf '%s\n' "$out" | head -5 >&2
  fi
done

echo "fuzz_compiler_smoke: iterations=$ITERS pass=$pass fail=$fail kinds=${#seen_kinds[@]}"
if [ "$fail" -ne 0 ]; then
  exit 1
fi
exit 0
