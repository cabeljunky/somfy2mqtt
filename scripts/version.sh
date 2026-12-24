#!/usr/bin/env bash
# Print the version of the next release: yyyy.m.index, such as 2026.12.0 (ADR-30). A SemVer version, for Cargo, Helm and
# the container tags: the month has no leading zero (2027.1.0), and the index starts at 0 in every month (UTC), one higher
# than the highest tag of that month. It only prints: GitHub Actions makes the tag, after the tests (docs/versions.md).
#
#   scripts/version.sh [yyyy.m]     default: this month
# shellcheck source=lib.sh
. "$(dirname "$0")/lib.sh"

month=${1:-$(date -u +%Y).$((10#$(date -u +%m)))}
[[ $month =~ ^[0-9]{4}\.([1-9]|1[0-2])$ ]] || usage
# the dots of $month match any character, but git only lists the tags of this month
last=$(git tag --list "$month.*" | sed -nE "s/^$month\.(0|[1-9][0-9]*)$/\1/p" | sort -n | tail -n 1)
if [ -z "$last" ]; then echo "$month.0"; else echo "$month.$((last + 1))"; fi
