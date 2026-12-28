#!/usr/bin/env bash
set -euo pipefail
artifacts="${1:-target/release}"
case "$(uname -s)" in
  Darwin) rpath='@loader_path' ;;
  *) rpath='$ORIGIN' ;;
esac
cc -std=c11 -Wall -Wextra -Werror -Iinclude examples/monitor.c \
  -L"$artifacts" -lltaskmgr_monitor -Wl,-rpath,"$rpath" -o "$artifacts/monitor-c"
"$artifacts/monitor-c" > "$artifacts/monitor-c.jsonl"
test "$(wc -l < "$artifacts/monitor-c.jsonl")" -eq 2
echo 'C ABI smoke test passed (two JSON snapshots).'
