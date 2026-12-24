#!/usr/bin/env bash
# Give the crate the version of the release (ADR-31): Cargo.toml and Cargo.lock, before the build of a merge, so that the
# binaries and the image say which release they are (OpenTelemetry, the Home Assistant discovery, the log). In Git the
# version is the placeholder 0.0.0: a build of a pull request or by hand is no release.
#
#   scripts/cargo-version.sh <version>     such as 2026.12.0 (scripts/version.sh)
# shellcheck source=lib.sh
. "$(dirname "$0")/lib.sh"

v=$(release_version "${1:-}")
# set <file> <awk program>: the program rewrites the file, which must then hold the new version once
set_in() {
  local tmp
  tmp=$(mktemp)
  awk -v v="$v" "$2" "$1" > "$tmp" && mv "$tmp" "$1"
  [ "$(grep -c "^version = \"$v\"$" "$1")" -ge 1 ] || die "no version $v in $1"
}
# the version of [package], not that of a dependency
# shellcheck disable=SC2016  # an awk program, not the shell
set_in Cargo.toml '
  /^\[/ { p = ($0 == "[package]") }
  p && !done && /^version = / { print "version = \"" v "\""; done = 1; next }
  { print }'
# the version of the package somfy2mqtt itself, on the line after its name
# shellcheck disable=SC2016  # an awk program, not the shell
set_in Cargo.lock '
  own && /^version = / { print "version = \"" v "\""; own = 0; next }
  { own = ($0 == "name = \"somfy2mqtt\""); print }'
ok "Cargo.toml and Cargo.lock: version $v"
