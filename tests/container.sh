#!/usr/bin/env bash
# Test a built container image: its files and settings (container-structure-test), then start it without GPIO and check
# the probes, the health check of the image, the log on the console, a reload and a graceful stop. Needs Docker; about a
# minute.
#
#   tests/container.sh [image]      default: somfy2mqtt:dev (task image:build)
#
# The image may be of another platform, such as linux/arm/v7 (Pi 2): Docker runs it with QEMU (binfmt), as Docker Desktop
# does by itself; on Linux: docker run --privileged tonistiigi/binfmt --install arm.
#
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/.."
[ "${1:-}" != -h ] || { sed -n '2,6p' "$0" | sed 's/^# \{0,1\}//'; exit 0; }

IMAGE=${1:-somfy2mqtt:dev} NAME=somfy2mqtt-test-$$
command -v container-structure-test >/dev/null || { echo "ERROR missing tool: container-structure-test (see: task tools:check)" >&2; exit 1; }
docker image inspect "$IMAGE" >/dev/null 2>&1 || { echo "ERROR no image $IMAGE: run task image:build" >&2; exit 1; }

PLATFORM=$(docker image inspect -f '{{.Os}}/{{.Architecture}}{{if .Variant}}/{{.Variant}}{{end}}' "$IMAGE")
echo "      $IMAGE ($PLATFORM)"
container-structure-test test --image "$IMAGE" --platform "$PLATFORM" --config tests/container-structure-test.yaml

failed=0
check() { if [ "$2" = "$3" ]; then echo "OK    $1"; else echo "FAIL  $1: expected $2, got $3" >&2; failed=1; fi; }
# probe <startup|live|ready>: the exit code of the health check of the image, which asks /startupz, /livez or /readyz.
# Through docker exec, so it works without a published port, also in the devcontainer.
probe() { if docker exec "$NAME" /opt/somfy/somfy2mqtt -healthcheck "$1" >/dev/null 2>&1; then echo 0; else echo $?; fi; }

# no Raspberry Pi and no MQTT broker: no GPIO, nothing is transmitted
docker run -d --name "$NAME" --platform "$PLATFORM" -e SOMFY_GPIO=none "$IMAGE" >/dev/null
trap 'docker rm -f "$NAME" >/dev/null 2>&1 || true' EXIT
for _ in $(seq 1 30); do [ "$(probe startup)" = 0 ] && break; sleep 1; done
check "it starts" 0 "$(probe startup)"
check "it is live" 0 "$(probe live)"
check "without a broker it is not ready" 1 "$(probe ready)"
health=$(docker inspect -f '{{.State.Health.Status}}' "$NAME")
case $health in healthy|starting) health=ok ;; esac
check "Docker sees it as healthy or starting" ok "$health"
# stdout only: the log lines, in the format of the log file (ADR-26)
check "the log says the version of the binary" yes "$(grep -q 'somfy2mqtt [0-9][0-9.]* starting' < <(docker logs "$NAME" 2>/dev/null) && echo yes || echo no)"
check "the log goes to the console" yes "$(grep -q ' : \[INFO\] (' < <(docker logs "$NAME" 2>/dev/null) && echo yes || echo no)"
# SIGHUP reloads it (ADR-27): it starts again in the same container, still PID 1
docker kill -s HUP "$NAME" >/dev/null
for _ in $(seq 1 30); do [ "$(docker logs "$NAME" 2>/dev/null | grep -c 'Reloading: starting again')" -ge 1 ] && break; sleep 1; done
for _ in $(seq 1 30); do [ "$(probe startup)" = 0 ] && break; sleep 1; done
check "a reload starts it again in the same container" "true 0" "$(docker inspect -f '{{.State.Running}} {{.RestartCount}}' "$NAME")"
check "after the reload it starts" 0 "$(probe startup)"
docker stop -t 20 "$NAME" >/dev/null
check "a graceful stop" 0 "$(docker inspect -f '{{.State.ExitCode}}' "$NAME")"
[ "$failed" = 0 ] || { docker logs "$NAME" >&2; exit 1; }
echo "OK    container $IMAGE"
