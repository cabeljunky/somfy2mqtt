#!/usr/bin/env bash
# Print the version of the next release: yyyymm.index, such as 202612.0. The index starts at 0 in every month (UTC), and is one
# higher than the highest tag of that month. It only prints: GitHub Actions makes the tag, after the tests (docs/versions.md).
#
#   scripts/version.sh [yyyymm]     default: this month
# shellcheck source=lib.sh
. "$(dirname "$0")/lib.sh"

month=${1:-$(date -u +%Y%m)}
[[ $month =~ ^[0-9]{4}(0[1-9]|1[0-2])$ ]] || usage
last=$(git tag --list "$month.*" | sed -nE "s/^$month\.(0|[1-9][0-9]*)$/\1/p" | sort -n | tail -n 1)
if [ -z "$last" ]; then echo "$month.0"; else echo "$month.$((last + 1))"; fi
