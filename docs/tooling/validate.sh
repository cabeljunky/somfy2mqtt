#!/usr/bin/env bash
# Check the CALM model in docs/calm: first check_calm.py (references), then the CALM CLI (the schemas of CALM 1.0, and every control
# against its requirement in docs/calm/controls).
set -euo pipefail

cd "$(dirname "${BASH_SOURCE[0]}")"
python3 check_calm.py --model ..
model=$(basename ../calm/*.architecture.json)
log=$(mktemp)
trap 'rm -f "$log"; rm -rf .build' EXIT
status=0
./calm-cli.sh validate -a "$model" -u url-mapping.json --strict -f pretty > "$log" 2>&1 || status=$?
grep -v 'file-system-document-loader' "$log" || true
exit "$status"
