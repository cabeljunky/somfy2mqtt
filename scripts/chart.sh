#!/usr/bin/env bash
# The Helm chart of somfy2mqtt, charts/somfy2mqtt (ADR-16).
#
#   scripts/chart.sh lint                    helm lint, also with every option on
#   scripts/chart.sh package <version> [dir] build/somfy2mqtt-<version>.0.tgz (or in dir), for the image of that release
#   scripts/chart.sh push <version> [dir]    push that package to oci://CHART_REPOSITORY
#
# The package points at IMAGE_REPOSITORY:<version> when IMAGE_REPOSITORY is set (.env): a release installs from your
# registry. CHART_REPOSITORY (.env) defaults to the folder of IMAGE_REPOSITORY with /charts, such as ghcr.io/me/charts.
# Log in first: helm registry login <host>.
# shellcheck source=lib.sh
. "$(dirname "$0")/lib.sh"

CHART=charts/somfy2mqtt

version() { [[ ${1:-} =~ ^[0-9]{6}\.[0-9]+$ ]] || die "'${1:-}' is not a release version such as 202612.0 (scripts/version.sh)"; echo "$1"; }

cmd_lint() {
  require helm
  helm lint --strict "$CHART"
  helm lint --strict "$CHART" --set image.registry=registry.example.com --set config.existingSecret=somfy2mqtt-config \
    --set hostNetwork=true --set httpPort=8080 --set ingress.enabled=true --set persistence.log.enabled=false \
    --set opentelemetry.endpoint=http://otel:4318 --set gpio.mode=pigpio
  helm lint --strict "$CHART" --set openbao.enabled=true --set openbao.config.key=somfy2mqtt \
    --set openbao.otlpHeaders.key=somfy2mqtt --set openbao.trustedCA.key=somfy2mqtt --set openbao.ingressTLS.key=somfy2mqtt/tls \
    --set ingress.enabled=true --set networkPolicy.enabled=false
  ok "chart lint"
}

cmd_package() {
  local v dir tmp
  v=$(version "${1:-}"); dir=${2:-build}
  require helm; require yq
  tmp=$(mktemp -d); mkdir -p "$dir"
  cp -R "$CHART" "$tmp/"
  if [ -n "${IMAGE_REPOSITORY:-}" ]; then
    REPO=$IMAGE_REPOSITORY yq -i '.image.repository = strenv(REPO)' "$tmp/somfy2mqtt/values.yaml"
  fi
  helm package "$tmp/somfy2mqtt" --version "$v.0" --app-version "$v" --destination "$dir" >/dev/null
  rm -rf "$tmp"
  ok "chart $dir/somfy2mqtt-$v.0.tgz (image ${IMAGE_REPOSITORY:-somfy2mqtt}:$v)"
}

cmd_push() {
  local v dir repository
  v=$(version "${1:-}"); dir=${2:-build}
  repository=${CHART_REPOSITORY:-}
  if [ -z "$repository" ] && [ -n "${IMAGE_REPOSITORY:-}" ]; then repository=${IMAGE_REPOSITORY%/*}/charts; fi
  [ -n "$repository" ] || die "CHART_REPOSITORY and IMAGE_REPOSITORY are empty: set one in .env"
  [ -f "$dir/somfy2mqtt-$v.0.tgz" ] || die "no $dir/somfy2mqtt-$v.0.tgz: scripts/chart.sh package $v first"
  require helm
  helm push "$dir/somfy2mqtt-$v.0.tgz" "oci://${repository#oci://}"
  ok "chart oci://${repository#oci://}/somfy2mqtt:$v.0"
}

cmd=${1:-}; shift || true
case $cmd in
  lint|package|push) "cmd_$cmd" "$@" ;;
  *) die "usage: scripts/chart.sh lint | package <version> [dir] | push <version> [dir]" ;;
esac
