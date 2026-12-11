#!/bin/sh
# PreToolUse delegate. Host contract: docs/HOOKS.md. The rewrite decision lives in `esuna hook claude`.
# A missing binary exits 0 so the host still runs the original command.
if [ -n "${ESUNA_BIN:-}" ] && [ -x "$ESUNA_BIN" ]; then
  bin=$ESUNA_BIN
elif command -v esuna >/dev/null 2>&1; then
  bin=esuna
else
  exit 0
fi
exec "$bin" hook claude
