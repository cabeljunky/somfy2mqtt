#!/bin/sh
# The build stage of the Containerfile runs this, on Alpine (busybox sh): a static musl binary of somfy2mqtt for the
# platform of the image (TARGETARCH, TARGETVARIANT), compiled on the platform of the build machine (ADR-20). It is not
# run on a computer: task image:build uses it through docker buildx.
#
# Another platform than the build machine: rust-lld links (Rust brings musl), and clang compiles the C of a feature such
# as otel-tls against an Alpine sysroot of that platform, made by apk with the Alpine keys of that platform.
# cargo auditable puts the crates into the binary, so that the SBOM of the image lists them (ADR-23).
# Output: /out/somfy2mqtt.
set -eu

case "${TARGETARCH:-}/${TARGETVARIANT:-}" in
  amd64/*) target=x86_64-unknown-linux-musl apk_arch=x86_64 triple=x86_64-alpine-linux-musl ;;
  arm64/*) target=aarch64-unknown-linux-musl apk_arch=aarch64 triple=aarch64-alpine-linux-musl ;;
  arm/v7) target=armv7-unknown-linux-musleabihf apk_arch=armv7 triple=armv7-alpine-linux-musleabihf ;;
  *) echo "ERROR no image for linux/${TARGETARCH:-?}${TARGETVARIANT:+/$TARGETVARIANT}: amd64, arm64 or arm/v7" >&2; exit 1 ;;
esac

# rustup reads it itself, and an empty one is no server for it
if [ -n "${RUSTUP_DIST_SERVER:-}" ]; then export RUSTUP_DIST_SERVER; else unset RUSTUP_DIST_SERVER; fi
host=$(rustc -vV | sed -n 's/^host: //p')
rustup target add "$target"

if [ "$target" != "$host" ]; then
  upper=$(echo "$target" | tr 'a-z-' 'A-Z_') lower=$(echo "$target" | tr '-' '_')
  sysroot=/sysroot/$apk_arch
  mkdir -p "$sysroot"
  apk --root "$sysroot" --arch "$apk_arch" --initdb --keys-dir "/usr/share/apk/keys/$apk_arch" \
    --repositories-file /etc/apk/repositories --no-cache --quiet add musl-dev
  export "CARGO_TARGET_${upper}_LINKER=rust-lld" "CC_$lower=clang --target=$triple --sysroot=$sysroot" "AR_$lower=llvm-ar"
fi

# shellcheck disable=SC2086  # CARGO_FEATURES is a list of features
cargo auditable build --release --locked --target "$target" ${CARGO_FEATURES:+--features "$CARGO_FEATURES"}
mkdir -p /out
cp "target/$target/release/somfy2mqtt" /out/somfy2mqtt
echo "OK    somfy2mqtt for $target (built on $host)"
