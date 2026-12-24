#!/bin/bash
# Installs a systemd service that runs somfy2mqtt from this directory.
#   PI_SOMFY_CONFIG        config file (default: ./operateShutters.conf)
#   PI_SOMFY_SERVICE_NAME  unit name (default: pi-somfy)
#   PI_SOMFY_ARGS          arguments (default: -a)
#   PI_SOMFY_BIN           binary (default: ./somfy2mqtt or target/release/somfy2mqtt)
set -euo pipefail

APP_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
CONFIG_FILE="${PI_SOMFY_CONFIG:-$APP_DIR/operateShutters.conf}"
SERVICE_NAME="${PI_SOMFY_SERVICE_NAME:-pi-somfy}"
SERVICE_FILE="/etc/systemd/system/${SERVICE_NAME}.service"
APP_ARGS="${PI_SOMFY_ARGS:--a}"

if [ -n "${PI_SOMFY_BIN:-}" ]; then
    BIN="$PI_SOMFY_BIN"
elif [ -x "$APP_DIR/somfy2mqtt" ]; then
    BIN="$APP_DIR/somfy2mqtt"
else
    BIN="$APP_DIR/target/release/somfy2mqtt"
fi
if [ ! -x "$BIN" ]; then
    echo "somfy2mqtt binary not found; run 'cargo build --release' first" >&2
    exit 1
fi

if [ ! -f "$CONFIG_FILE" ]; then
    cp "$APP_DIR/defaultConfig.conf" "$CONFIG_FILE"
fi

if [ "$(id -u)" -eq 0 ]; then
    SUDO=()
else
    SUDO=(sudo)
fi

"${SUDO[@]}" tee "$SERVICE_FILE" >/dev/null <<SERVICE
[Unit]
Description=Pi Somfy Shutter Service
After=network-online.target
Wants=network-online.target

[Service]
Type=simple
WorkingDirectory=$APP_DIR
Environment=SOMFY_HTML_DIR=$APP_DIR/html
ExecStart=$BIN -c $CONFIG_FILE $APP_ARGS
Restart=on-failure
RestartSec=5

[Install]
WantedBy=multi-user.target
SERVICE

"${SUDO[@]}" systemctl daemon-reload
"${SUDO[@]}" systemctl enable --now "$SERVICE_NAME"
echo "Installed and started $SERVICE_NAME ($SERVICE_FILE)"
