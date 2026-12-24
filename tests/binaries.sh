#!/usr/bin/env bash
# Start every binary of build/ on a QEMU model of the CPU of its Raspberry Pi, and see that it runs (-h). Runs in the
# devcontainer, which has qemu-user and the libraries of every target; GitHub Actions runs it after task build.
#
#   tests/binaries.sh [build dir]
#
# The CPU per binary: its own (rpi*), or the oldest board it is for (linux-*). QEMU has no 32-bit model of the Cortex-A53,
# A72 or A76: the rpi3/4/5-armv7 ones start on "max", an ARMv8 CPU in 32-bit mode. Not tested: a real Pi.
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/.."
# shellcheck source=../scripts/lib.sh
. scripts/lib.sh
dir=${1:-build}
failed=0 count=0
pass() { count=$((count + 1)); }
fail() { failed=$((failed + 1)) count=$((count + 1)); printf 'FAIL  %s\n' "$1" >&2; [ -z "${2:-}" ] || printf '%s\n' "$2" >&2; }

# qemu <Rust target> <CPU of the build>: the emulator and its CPU model
qemu() {
  case $1 in
    aarch64-*) echo "qemu-aarch64 -L /usr/aarch64-linux-gnu -cpu ${2:-cortex-a53}" ;;   # linux-arm64: the Pi 3
    armv7-*)
      case ${2:-} in ''|cortex-a7) echo "qemu-arm -L /usr/arm-linux-gnueabihf -cpu cortex-a7" ;;  # linux-armv7: the Pi 2
                     *) echo "qemu-arm -L /usr/arm-linux-gnueabihf -cpu max" ;; esac ;;
    x86_64-*) echo "qemu-x86_64 -L /usr/x86_64-linux-gnu -cpu qemu64" ;;
  esac
}
# the libraries of the machine itself are in /, not in /usr/<triplet>
native_lib() { case $(uname -m) in aarch64|arm64) echo /usr/aarch64-linux-gnu ;; x86_64) echo /usr/x86_64-linux-gnu ;; esac; }

ls "$dir"/somfy2mqtt-* >/dev/null 2>&1 || { echo "ERROR no binaries in $dir: task build -- all" >&2; exit 1; }
boards=""
for name in $(target_names); do
  file=$dir/somfy2mqtt-$name
  [ -f "$file" ] || continue
  target=$(target_of "$name"); target=${target%% *}
  cpu=$(target_cpu "$name")
  read -r -a cmd <<< "$(qemu "$target" "$cpu")"
  [ "${cmd[2]}" != "$(native_lib)" ] || cmd[2]=/
  command -v "${cmd[0]}" >/dev/null || { echo "ERROR ${cmd[0]} is missing: run this in the devcontainer" >&2; exit 1; }
  if out=$("${cmd[@]}" "$file" -h 2>&1) && grep -q "^usage: somfy2mqtt" <<< "$out"; then
    pass; printf 'OK    %-12s on %s %s\n' "$name" "${cmd[0]#qemu-}" "${cmd[4]}"
    case $name in rpi*) boards="$boards ${name%%-*}" ;; esac
  else
    fail "every binary starts on a model of the CPU of its Raspberry Pi: $name (${cmd[*]})" "$(head -5 <<< "$out")"
  fi
done
# with all of them built (task build -- all; not one job of the matrix in GitHub Actions): one for each board
all=1
for name in $(target_names); do [ -f "$dir/somfy2mqtt-$name" ] || all=0; done
if [ "$all" = 1 ]; then
  got=$(tr ' ' '\n' <<< "$boards" | sed '/^$/d' | sort -u | xargs)
  if [ "$got" = "rpi2 rpi3 rpi4 rpi5" ]; then pass; else fail "a binary for every Raspberry Pi 2, 3, 4 and 5" "      got: $got"; fi
fi

[ "$failed" = 0 ] || { echo "$failed of $count binary tests failed" >&2; exit 1; }
echo "OK    $count binaries start on the CPU of their Raspberry Pi"
