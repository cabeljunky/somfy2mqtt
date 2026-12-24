#!/usr/bin/env bash
# Run the FINOS CALM CLI (calm <arguments>) in docs/calm, for validate.sh and generate.sh.
#
# CALM_CLI=container (default): in the image of calm-cli.Containerfile, without network. It is built on first use. The files go in and
#   out through a pipe, so this also works in a devcontainer that uses the Docker of the computer.
# CALM_CLI=local: with npx, and the Chromium of CALM_BROWSER.
#
# Other settings: NODE_IMAGE (a mirror of the base image), CALM_CLI_VERSION, CONTAINER_ENGINE (docker or podman).
set -euo pipefail

cd "$(dirname "${BASH_SOURCE[0]}")"
version=${CALM_CLI_VERSION:-1.76.0} engine=${CONTAINER_ENGINE:-docker}
image=calm-cli:$version

if [ "${CALM_CLI:-container}" = local ]; then
  cd ../calm
  exec npx --yes "@finos/calm-cli@$version" "$@"
fi
args=(--build-arg "CALM_CLI_VERSION=$version")
[ -z "${NODE_IMAGE:-}" ] || args+=(--build-arg "NODE_IMAGE=$NODE_IMAGE")
"$engine" build --quiet "${args[@]}" -t "$image" -f calm-cli.Containerfile . >/dev/null
mkdir -p .build
# The result is a tar file on stdout, and the messages of the CLI go to stderr
# shellcheck disable=SC2016  # the container expands it
COPYFILE_DISABLE=1 tar -C .. --exclude .build -cf - calm tooling |
  "$engine" run --rm -i --network none --entrypoint sh "$image" -c '
    mkdir /tmp/docs && cd /tmp/docs && tar -xf - && mkdir -p tooling/.build && cd calm
    calm "$@" >&2 </dev/null; status=$?
    tar -C ../tooling/.build -cf - .; exit $status' calm "$@" | tar -C .build -xf -
