#!/bin/sh

set -eu

CONFIG="${CONFIG:-/opt/somfy/config/operateShutters.conf}"

exec python /opt/somfy/operateShutters.py -c "$CONFIG" -a -m
