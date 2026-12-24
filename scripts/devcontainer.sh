#!/usr/bin/env bash
# Run a command in the devcontainer: the service devcontainer of .devcontainer/compose.yaml, with the .env of the repository. Inside the devcontainer the command
# just runs. The image is built on first use, and again when its Dockerfile changes.
#
#   scripts/devcontainer.sh <command> [argument...]
#   scripts/devcontainer.sh                            a shell
#
# Examples: scripts/devcontainer.sh scripts/build.sh pi        scripts/devcontainer.sh cargo test
# shellcheck source=lib.sh
. "$(dirname "$0")/lib.sh"

case ${1:-} in -h|--help) usage 0 ;; esac
[ $# -gt 0 ] || set -- bash
if [ -n "${SOMFY_DEVCONTAINER:-}" ]; then exec "$@"; fi

require docker
args=(compose --file .devcontainer/compose.yaml)
# Docker Compose reads the .env next to the compose file; the settings are in the one of the repository
[ ! -f .env ] || args+=(--env-file .env)
args+=(run --rm --build --quiet-build)
# a terminal only when there is one, so that it also works in CI
[ -t 0 ] && [ -t 1 ] || args+=(--no-TTY --interactive=false)
# On Linux the files in the workspace keep the owner of the caller, and the group of the Docker socket gives access to Docker.
# Docker Desktop (Mac) keeps the owner by itself; there the socket gets the group docker, as devcontainer.json does.
if [ "$(uname -s)" = Linux ]; then
  args+=(--user "$(id -u):$(id -g)" --env HOME=/tmp)
  DOCKER_GID=$(stat -c %g /var/run/docker.sock 2>/dev/null || echo docker)
  export DOCKER_GID
  exec docker "${args[@]}" devcontainer "$@"
fi
# shellcheck disable=SC2016  # expanded in the devcontainer
exec docker "${args[@]}" devcontainer bash -c 'sudo chgrp docker /var/run/docker.sock 2>/dev/null || true; exec "$@"' devcontainer "$@"
