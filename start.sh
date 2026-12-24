#!/bin/bash
set -euo pipefail

APP_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
CONFIG_FILE="${PI_SOMFY_CONFIG:-$APP_DIR/operateShutters.conf}"

if [ -n "${PI_SOMFY_BIN:-}" ]; then
    BIN="$PI_SOMFY_BIN"
elif [ -x "$APP_DIR/somfy2mqtt" ]; then
    BIN="$APP_DIR/somfy2mqtt"
else
    BIN="$APP_DIR/target/release/somfy2mqtt"
fi

if [ "$#" -eq 0 ]; then
    set -- -a -m
fi

export SOMFY_HTML_DIR="${SOMFY_HTML_DIR:-$APP_DIR/html}"
exec "$BIN" -c "$CONFIG_FILE" "$@"
