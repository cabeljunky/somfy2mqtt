#!/usr/bin/env bash
# Build the release binaries of somfy2mqtt, as build/somfy2mqtt-<target>. Needs the linkers of the devcontainer:
# task build runs this there (scripts/devcontainer.sh).
#
#   scripts/build.sh [target...]    default: pi
#
#   linux-arm64    Raspberry Pi OS 64-bit (Pi 3, 4, 5, Zero 2)
#   linux-armv7    Raspberry Pi OS 32-bit (Pi 2 and newer)
#   linux-amd64    PCs
#   rpi2-armv7     for the Cortex-A7 of the Raspberry Pi 2, 32-bit OS
#   rpi3-arm64, rpi3-armv7, rpi4-arm64, rpi4-armv7, rpi5-arm64, rpi5-armv7
#                  for the CPU of that Raspberry Pi (Cortex-A53, A72, A76), 64-bit or 32-bit OS; not for an older Pi
#   pi             linux-arm64, linux-armv7 and the rpi* ones
#   host           the architecture of the machine that runs this
#   all            all of them
#
# CARGO_FEATURES (.env): extra cargo features, such as otel-tls.
# shellcheck source=lib.sh
. "$(dirname "$0")/lib.sh"
require cargo

[ $# -gt 0 ] || set -- pi
names=()
for arg in "$@"; do
  case $arg in
    -h|--help) usage 0 ;;
    pi) while IFS= read -r name; do [[ $name == linux-amd64 ]] || names+=("$name"); done < <(target_names) ;;
    host) names+=("$(host_target)") ;;
    all) while IFS= read -r name; do names+=("$name"); done < <(target_names) ;;
    *) rust_target "$arg" >/dev/null; names+=("$arg") ;;
  esac
done

mkdir -p build
target_dir=${CARGO_TARGET_DIR:-target}
for name in "${names[@]}"; do
  target=$(rust_target "$name")
  cpu=$(target_cpu "$name")
  dir=$target_dir flags=${RUSTFLAGS:-}
  # a folder per CPU: other RUSTFLAGS would build everything again, every time
  if [ -n "$cpu" ]; then dir=$target_dir/cpu-$cpu flags="$flags -C target-cpu=$cpu"; fi
  info "cargo build --release --target $target${cpu:+ (CPU $cpu)}${CARGO_FEATURES:+ --features $CARGO_FEATURES}"
  CARGO_TARGET_DIR=$dir RUSTFLAGS=${flags# } \
    cargo build --release --locked --target "$target" ${CARGO_FEATURES:+--features "$CARGO_FEATURES"}
  cp "$dir/$target/release/somfy2mqtt" "build/somfy2mqtt-$name"
  ok "build/somfy2mqtt-$name"
done
