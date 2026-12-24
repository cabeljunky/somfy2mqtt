#!/usr/bin/env bash
# Make the pages of the architecture from the CALM model in docs/calm. Needs Docker and Python.
#
#   1. validate.sh checks the model
#   2. calm docify makes index.md and a page with a diagram for every node, relationship and flow
#   3. the same for templates/uml: the application flow, which CALM cannot describe
#   4. postprocess.py puts the pages in docs/
#
# calm-cli.sh has the settings.
set -euo pipefail

cd "$(dirname "${BASH_SOURCE[0]}")"
./validate.sh
trap 'rm -rf .build' EXIT
rm -rf .build
mkdir .build
model=$(basename ../calm/*.architecture.json)
browser=()
if [ "${CALM_CLI:-container}" != local ]; then browser=(--browser-path /usr/bin/chromium-browser)
elif [ -n "${CALM_BROWSER:-}" ]; then browser=(--browser-path "$CALM_BROWSER"); fi

# docify <argument...>: the CLI writes a line per file, so only show what matters
docify() {
  ./calm-cli.sh docify -a "$model" -u url-mapping.json --export-diagrams svg "$@" ${browser[@]+"${browser[@]}"} > "$log" 2>&1 ||
    { cat "$log" >&2; echo "ERROR calm docify failed" >&2; exit 1; }
  grep -iE 'warn|error' "$log" || true
}
log=.build/docify.log
docify -o ../tooling/.build/site
docify -o ../tooling/.build/uml -d ../tooling/templates/uml
python3 postprocess.py .build ..
