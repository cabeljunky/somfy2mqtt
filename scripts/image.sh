#!/usr/bin/env bash
# The container image of somfy2mqtt (Containerfile): Alpine, distroless, nonroot, for every Raspberry Pi 2 to 5 (ADR-20),
# with the pinned base images of versions.env through the mirrors of .env.
#
#   scripts/image.sh build [tag] [arch]        build it; arch: amd64, arm64 or armv7 (default: this machine), on any
#                                              machine: the binary is cross-compiled, nothing runs for the target
#   scripts/image.sh push <version> [arch]     tag somfy2mqtt:dev as IMAGE_REPOSITORY:<version>-<arch>, and push it
#   scripts/image.sh index <version>           IMAGE_REPOSITORY:<version> for amd64, arm64 and arm/v7 (after their push)
#
# CARGO_FEATURES (.env): extra cargo features, such as otel-tls. CONTAINER_ENGINE: docker (default) or podman.
# shellcheck source=lib.sh
. "$(dirname "$0")/lib.sh"

ENGINE=${CONTAINER_ENGINE:-docker}
LOCAL=somfy2mqtt:dev
ARCHS=(amd64 arm64 armv7)

arch() { case $(uname -m) in x86_64|amd64) echo amd64 ;; aarch64|arm64) echo arm64 ;; armv7l) echo armv7 ;; *) die "no image for a $(uname -m) machine" ;; esac; }
# platform <arch>: the platform of docker for it
platform() {
  case $1 in amd64) echo linux/amd64 ;; arm64) echo linux/arm64 ;; armv7) echo linux/arm/v7 ;;
    *) die "no image for '$1': ${ARCHS[*]}" ;; esac
}
repository() { [ -n "${IMAGE_REPOSITORY:-}" ] || die "IMAGE_REPOSITORY is empty: set it in .env"; echo "$IMAGE_REPOSITORY"; }
version() { [[ ${1:-} =~ ^[0-9]{6}\.[0-9]+$ ]] || die "'${1:-}' is not a release version such as 202612.0 (scripts/version.sh)"; echo "$1"; }

cmd_build() {
  local tag=${1:-$LOCAL} a p
  a=${2:-}; [ -n "$a" ] || a=$(arch)
  p=$(platform "$a")
  require "$ENGINE"
  "$ENGINE" build --file Containerfile --platform "$p" --tag "$tag" \
    --build-arg "REGISTRY_DOCKER_IO=$(mirror_of docker.io)" \
    --build-arg "BASE_RUST=$BASE_RUST" --build-arg "BASE_ALPINE=$BASE_ALPINE" \
    --build-arg "ALPINE_MIRROR=${ALPINE_MIRROR:-}" --build-arg "CARGO_REGISTRY_MIRROR=${CARGO_REGISTRY_MIRROR:-}" \
    --build-arg "RUSTUP_DIST_SERVER=${RUSTUP_DIST_SERVER:-}" \
    --build-arg "CARGO_FEATURES=${CARGO_FEATURES:-}" .
  ok "image $tag ($p)"
}

cmd_push() {
  local repo v a
  # one at a time: a die in $(...) only ends the subshell
  repo=$(repository); v=$(version "${1:-}"); a=${2:-}; [ -n "$a" ] || a=$(arch)
  platform "$a" >/dev/null
  local target=$repo:$v-$a
  require "$ENGINE"
  "$ENGINE" tag "$LOCAL" "$target"
  "$ENGINE" push "$target"
  ok "pushed $target"
}

cmd_index() {
  local repo v
  repo=$(repository); v=$(version "${1:-}")
  require docker
  docker buildx imagetools create --tag "$repo:$v" "$repo:$v-amd64" "$repo:$v-arm64" "$repo:$v-armv7"
  ok "pushed $repo:$v (amd64, arm64, arm/v7)"
}

case ${1:-} in
  build) shift; cmd_build "$@" ;;
  push) cmd_push "${2:-}" "${3:-}" ;;
  index) cmd_index "${2:-}" ;;
  *) usage ;;
esac
