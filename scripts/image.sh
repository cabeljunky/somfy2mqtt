#!/usr/bin/env bash
# The container image of somfy2mqtt (Containerfile): Alpine, distroless, nonroot, for every Raspberry Pi 2 to 5 (ADR-20),
# with the pinned base images of versions.env through the mirrors of .env.
#
#   scripts/image.sh build [tag] [arch]      build it for one platform, to test it; arch: amd64, arm64 or armv7 (default:
#                                            this machine), on any machine: the binary is cross-compiled
#   scripts/image.sh release                 the multi-arch image of a release (ADR-23): one build for amd64, arm64 and
#                                            arm/v7, with an SBOM and provenance, pushed to IMAGE_REPOSITORY by digest
#                                            only, without a tag; prints IMAGE_REPOSITORY@<digest>
#   scripts/image.sh pull <digest> [arch]    the image of one platform of it, as somfy2mqtt:dev for tests/container.sh
#   scripts/image.sh mark <commit> <digest>  after all tests of a merge: IMAGE_REPOSITORY:sha-<commit> (ADR-25)
#   scripts/image.sh resolve <commit>        the digest of the tested image of a commit (its tag sha-<commit>)
#   scripts/image.sh tag <version> <digest>  the promotion: IMAGE_REPOSITORY:<version>, the one tag of a release
#   scripts/image.sh vex <digest>            vex.json as a signed OpenVEX attestation of the image (cosign, keyless)
#
# CARGO_FEATURES (.env): extra cargo features, such as otel-tls. CONTAINER_ENGINE: docker (default) or podman, for build.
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

# BUILD_ARGS: the build arguments of every build, the pinned base images through the mirrors of .env
BUILD_ARGS=(--build-arg "REGISTRY_DOCKER_IO=$(mirror_of docker.io)"
  --build-arg "BASE_RUST=$BASE_RUST" --build-arg "BASE_ALPINE=$BASE_ALPINE"
  --build-arg "ALPINE_MIRROR=${ALPINE_MIRROR:-}" --build-arg "CARGO_REGISTRY_MIRROR=${CARGO_REGISTRY_MIRROR:-}"
  --build-arg "RUSTUP_DIST_SERVER=${RUSTUP_DIST_SERVER:-}"
  --build-arg "CARGO_FEATURES=${CARGO_FEATURES:-}" --build-arg "GITHUB_MIRROR=${GITHUB_MIRROR:-https://github.com}"
  --build-arg "CARGO_AUDITABLE=$CARGO_AUDITABLE" --build-arg "CARGO_AUDITABLE_SHA256_X86_64=$CARGO_AUDITABLE_SHA256_X86_64"
  --build-arg "CARGO_AUDITABLE_SHA256_AARCH64=$CARGO_AUDITABLE_SHA256_AARCH64")

cmd_build() {
  local tag=${1:-$LOCAL} a p
  a=${2:-}; [ -n "$a" ] || a=$(arch)
  p=$(platform "$a")
  require "$ENGINE"
  "$ENGINE" build --file Containerfile --platform "$p" --tag "$tag" "${BUILD_ARGS[@]}" .
  ok "image $tag ($p)"
}

# digest <value>: a digest sha256:..., also from IMAGE_REPOSITORY@sha256:...
digest() { [[ ${1:-} =~ (sha256:[0-9a-f]{64})$ ]] || die "'${1:-}' is not a digest such as sha256:..."; echo "${BASH_REMATCH[1]}"; }

# builder: a BuildKit of the pinned version (BUILDKIT), that can build several platforms and attestations. The CA
# certificates of certs/ca are trusted for the registry and the mirror of docker.io. Its name has the digest of BUILDKIT,
# so that another pin gets a builder of its own.
builder() {
  local name config host crt
  name=somfy2mqtt-release-$(digest "$BUILDKIT" | cut -c 8-19)
  docker buildx inspect "$name" >/dev/null 2>&1 && { echo "$name"; return; }
  config=$(mktemp)
  for host in "$(mirror_of docker.io)" "${IMAGE_REPOSITORY%%/*}"; do
    host=${host%%/*}
    for crt in certs/ca/*.crt; do
      [ -e "$crt" ] || continue
      printf '[registry."%s"]\n  ca = ["%s"]\n' "$host" "$PWD/$crt" >> "$config"
    done
  done
  docker buildx create --name "$name" --driver docker-container \
    --driver-opt "image=$(image_from docker.io "$BUILDKIT")" --buildkitd-config "$config" --bootstrap >/dev/null ||
    die "cannot start BuildKit $BUILDKIT"
  rm -f "$config"
  echo "$name"
}

cmd_release() {
  local repo b meta d platforms=() a
  repo=$(repository)
  require docker jq
  for a in "${ARCHS[@]}"; do platforms+=("$(platform "$a")"); done
  b=$(builder)
  meta=$(mktemp)
  # the repository of the source links the image to it, such as a package of ghcr.io to its GitHub repository
  local source=() url
  if [ -n "${GITHUB_REPOSITORY:-}" ]; then
    url=${GITHUB_SERVER_URL:-https://github.com}/$GITHUB_REPOSITORY
    source=(--label "org.opencontainers.image.source=$url" --annotation "index:org.opencontainers.image.source=$url")
  fi
  docker buildx build --builder "$b" --file Containerfile --platform "$(IFS=,; echo "${platforms[*]}")" "${BUILD_ARGS[@]}" \
    ${source[@]+"${source[@]}"} --label org.opencontainers.image.licenses=GPL-3.0-or-later \
    --attest "type=sbom,generator=$(image_from docker.io "$SBOM_SCANNER")" --attest type=provenance,mode=min \
    --output "type=image,name=$repo,push-by-digest=true,name-canonical=true,push=true" \
    --metadata-file "$meta" . >&2 || die "the multi-arch build failed"
  d=$(jq -r '."containerimage.digest" // empty' "$meta"); rm -f "$meta"
  d=$(digest "$d")
  ok "pushed $repo@$d (${platforms[*]}, SBOM, provenance), without a tag" >&2
  echo "$repo@$d"
}

cmd_pull() {
  local repo d a p
  repo=$(repository); d=$(digest "${1:-}"); a=${2:-}; [ -n "$a" ] || a=$(arch)
  p=$(platform "$a")
  require docker
  docker pull --platform "$p" "$repo@$d"
  docker tag "$repo@$d" "$LOCAL"
  ok "$LOCAL is $repo@$d ($p)"
}

# commit <value>: a full commit id
commit() { [[ ${1:-} =~ ^[0-9a-f]{40}$ ]] || die "'${1:-}' is not a commit id (40 hex digits)"; echo "$1"; }

cmd_mark() {
  local repo c d
  repo=$(repository); c=$(commit "${1:-}"); d=$(digest "${2:-}")
  require crane
  crane tag "$repo@$d" "sha-$c"
  ok "tested: $repo:sha-$c ($d)"
}

cmd_resolve() {
  local repo c d
  repo=$(repository); c=$(commit "${1:-}")
  require crane
  d=$(crane digest "$repo:sha-$c" 2>/dev/null) ||
    die "no tested image $repo:sha-$c: only a commit that the build of main built and tested can be released"
  digest "$d"
}

cmd_tag() {
  local repo v d
  repo=$(repository); v=$(version "${1:-}"); d=$(digest "${2:-}")
  require crane
  crane tag "$repo@$d" "$v"
  ok "tagged $repo:$v ($d)"
}

# The OpenVEX document of vex.json, for this image: its id and time, and the image as the product of every statement
cmd_vex() {
  local repo d vex purl
  repo=$(repository); d=$(digest "${1:-}")
  require jq cosign
  if [ "$(jq '.statements | length' vex.json)" = 0 ]; then
    info "vex.json has no statements: no VEX for $repo@$d (OpenVEX needs at least one)"; return
  fi
  purl="pkg:oci/${repo##*/}@${d/:/%3A}?repository_url=$repo"
  vex=$(mktemp)
  jq --arg id "$repo@$d" --arg time "$(date -u +%Y-%m-%dT%H:%M:%SZ)" --arg purl "$purl" '
    del(.["$schema"]) | .["@id"] = "\($id)/vex" | .timestamp = $time
    | .statements |= map(.timestamp //= $time | .products = [{"@id": $purl}])' vex.json > "$vex" ||
    die "vex.json is not valid JSON"
  cosign attest --yes --type openvex --predicate "$vex" "$repo@$d" || die "cannot attest the VEX of $repo@$d"
  rm -f "$vex"
  ok "VEX of $repo@$d ($(jq '.statements | length' vex.json) statements), signed"
}

case ${1:-} in
  build) shift; cmd_build "$@" ;;
  release) cmd_release ;;
  pull) cmd_pull "${2:-}" "${3:-}" ;;
  mark) cmd_mark "${2:-}" "${3:-}" ;;
  resolve) cmd_resolve "${2:-}" ;;
  tag) cmd_tag "${2:-}" "${3:-}" ;;
  vex) cmd_vex "${2:-}" ;;
  *) usage ;;
esac
