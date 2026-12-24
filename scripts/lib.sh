# shellcheck shell=bash
# Shared helpers for the scripts in this folder. Source it: . "$(dirname "$0")/lib.sh"
# shellcheck disable=SC2034  # variables are used by the scripts that source this file
set -euo pipefail

ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
cd "$ROOT"

if [ -t 1 ]; then
  C_RED=$'\033[31m' C_YEL=$'\033[33m' C_GRN=$'\033[32m' C_DIM=$'\033[2m' C_OFF=$'\033[0m'
else
  C_RED='' C_YEL='' C_GRN='' C_DIM='' C_OFF=''
fi

log()  { printf '%s\n' "$*"; }
info() { printf '%s%s%s\n' "$C_DIM" "$*" "$C_OFF"; }
ok()   { printf '%sOK%s    %s\n' "$C_GRN" "$C_OFF" "$*"; }
warn() { printf '%sWARN%s  %s\n' "$C_YEL" "$C_OFF" "$*" >&2; }
err()  { printf '%sERROR%s %s\n' "$C_RED" "$C_OFF" "$*" >&2; }
die()  { err "$*"; exit 1; }

# usage: print the comment block at the top of the calling script
usage() { awk 'NR > 1 && !/^#/ { exit } NR > 1 && !/^# shellcheck/ { sub(/^# ?/, ""); print }' "$0"; exit "${1:-1}"; }

# require <tool>...: stop with a hint when a tool is missing
require() {
  local t missing=()
  for t in "$@"; do command -v "$t" >/dev/null || missing+=("$t"); done
  [ ${#missing[@]} -eq 0 ] || die "missing tool(s): ${missing[*]} (see: task tools:check)"
}

# in_list <item> <list...>
in_list() { local x=$1 i; shift; for i in "$@"; do [ "$i" = "$x" ] && return 0; done; return 1; }

sha256() { if command -v sha256sum >/dev/null; then sha256sum "$@"; else shasum -a 256 "$@"; fi; }

# load_env <file>: export KEY=value lines. Variables that are already set win. The file is read, not
# executed, so a value can contain any character.
load_env() {
  local line key value
  [ -f "$1" ] || return 0
  while IFS= read -r line || [ -n "$line" ]; do
    line=${line%$'\r'}
    [[ $line =~ ^[[:space:]]*(#|$) ]] && continue
    [[ $line =~ ^([A-Za-z_][A-Za-z0-9_]*)=(.*)$ ]] || die "$1: not a KEY=value line: ${line%%=*}"
    key=${BASH_REMATCH[1]} value=${BASH_REMATCH[2]}
    if [[ $value =~ ^\"(.*)\"$ || $value =~ ^\'(.*)\'$ ]]; then value=${BASH_REMATCH[1]}; fi
    [ -n "${!key+x}" ] || export "$key=$value"
  done < "$1"
}
load_env .env
load_env versions.env
load_env .env.example   # the defaults
# In GitHub Actions the image of a release goes to the registry of the repository when .env names none (ADR-24)
if [ -z "${IMAGE_REPOSITORY:-}" ] && [ "${GITHUB_ACTIONS:-}" = true ] && [ -n "${GITHUB_REPOSITORY:-}" ]; then
  IMAGE_REPOSITORY=ghcr.io/$(printf '%s' "$GITHUB_REPOSITORY" | tr '[:upper:]' '[:lower:]')
fi
# pip and rustup read these themselves, and an empty one is no index for them: unset means the public one
for _mirror in PIP_INDEX_URL RUSTUP_DIST_SERVER; do [ -n "${!_mirror:-}" ] || unset "$_mirror"; done
unset _mirror

# image_from <registry> <image>: the image through the mirror from .env, e.g. docker.io library/debian:13-slim
mirror_of() {
  local var
  var="REGISTRY_$(printf '%s' "$1" | tr '[:lower:]' '[:upper:]' | tr -c 'A-Z0-9' '_')"
  printf '%s' "${!var:-$1}"
}
image_from() { printf '%s/%s\n' "$(mirror_of "$1")" "$2"; }

# --- builds ------------------------------------------------------------------------------------------

# The binaries that task build makes: <name> <Rust target> [CPU]. The name is the suffix of build/somfy2mqtt-<name>.
# The linux-* ones run on every machine of their architecture; the rpi<n>-* ones are made for the CPU of that board
# (rustc -C target-cpu), and may not run on an older one: rpi5 uses instructions of ARMv8.2 that a Pi 3 or 4 does not have.
# The Pi 2 v1.1 has a Cortex-A7 and only a 32-bit OS; a Pi 2 v1.2 has the Cortex-A53 of the Pi 3, and runs the rpi2 or rpi3 ones.
# tests/binaries.sh starts each one on a QEMU model of its CPU (QEMU_CPUS).
TARGETS=(
  "linux-arm64 aarch64-unknown-linux-gnu"                # Raspberry Pi OS 64-bit: Pi 3, 4, 5, Zero 2
  "linux-armv7 armv7-unknown-linux-gnueabihf"            # Raspberry Pi OS 32-bit: Pi 2 and newer
  "linux-amd64 x86_64-unknown-linux-gnu"                 # PCs, and the container image on amd64
  "rpi2-armv7 armv7-unknown-linux-gnueabihf cortex-a7"   # Pi 2, 32-bit
  "rpi3-arm64 aarch64-unknown-linux-gnu cortex-a53"      # Pi 3 and Zero 2, 64-bit
  "rpi3-armv7 armv7-unknown-linux-gnueabihf cortex-a53"  # Pi 3 and Zero 2, 32-bit
  "rpi4-arm64 aarch64-unknown-linux-gnu cortex-a72"      # Pi 4, 400 and CM4, 64-bit
  "rpi4-armv7 armv7-unknown-linux-gnueabihf cortex-a72"  # Pi 4, 400 and CM4, 32-bit
  "rpi5-arm64 aarch64-unknown-linux-gnu cortex-a76"      # Pi 5, 500 and CM5, 64-bit
  "rpi5-armv7 armv7-unknown-linux-gnueabihf cortex-a76"  # Pi 5, 500 and CM5, 32-bit
)
target_names() { local t; for t in "${TARGETS[@]}"; do echo "${t%% *}"; done; }
# target_of <name>: "<Rust target> [CPU]" of a binary
target_of() {
  local t
  for t in "${TARGETS[@]}"; do [ "${t%% *}" != "$1" ] || { echo "${t#* }"; return; }; done
  die "no target '$1' (have: $(target_names | paste -sd ' ' -), host, pi, all)"
}
rust_target() { local t; t=$(target_of "$1"); echo "${t%% *}"; }
target_cpu() { local t; t=$(target_of "$1"); [ "${t#* }" = "$t" ] || echo "${t#* }"; }
# host_target: the name of the binary for the machine that runs this
host_target() {
  case $(uname -m) in
    x86_64|amd64) echo linux-amd64 ;;
    aarch64|arm64) echo linux-arm64 ;;
    armv7l) echo linux-armv7 ;;
    *) die "no target for a $(uname -m) machine" ;;
  esac
}

# toolchain: the Rust version of rust-toolchain.toml
toolchain() { sed -nE 's/^channel = "([^"]+)"$/\1/p' rust-toolchain.toml; }
# arg_default <file> <ARG>: the default of an ARG in a Dockerfile
arg_default() { sed -nE "s/^ARG $2=(.*)$/\1/p" "$1" | head -n 1; }

# A release version yyyy.m.index (scripts/version.sh, ADR-30): printed when it is one, else it stops.
release_version() {
  [[ ${1:-} =~ ^[0-9]{4}\.([1-9]|1[0-2])\.(0|[1-9][0-9]*)$ ]] ||
    die "'${1:-}' is not a release version such as 2026.12.0 (scripts/version.sh)"
  echo "$1"
}
