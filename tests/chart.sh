#!/usr/bin/env bash
# Tests of the Helm chart, charts/somfy2mqtt: what it renders for the values that matter (UC-17). Needs helm, yq and
# yamllint; no Kubernetes. helm push is a fake.
#
#   tests/chart.sh
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/.."
TMP=$(mktemp -d)
trap 'rm -rf "$TMP"' EXIT
failed=0 count=0
pass() { count=$((count + 1)); }
fail() { failed=$((failed + 1)) count=$((count + 1)); printf 'FAIL  %s\n' "$1" >&2; [ -z "${2:-}" ] || printf '%s\n' "$2" >&2; }
equal() { if [ "$2" = "$3" ]; then pass; else fail "$1" "      expected: $2
      got:      $3"; fi; }
for tool in helm yq yamllint; do command -v "$tool" >/dev/null || { echo "ERROR $tool is missing: task tools:install" >&2; exit 1; }; done

CHART=charts/somfy2mqtt
# render <name> [helm args]: the manifests in $TMP/<name>.yaml
render() { local name=$1; shift; helm template s "$CHART" "$@" > "$TMP/$name.yaml"; }
# of <name> <kind> <yq expression>
# (yq writes --- and an empty line for the other documents of the file)
of() { yq "select(.kind == \"$2\") | $3" "$TMP/$1.yaml" | sed -e '/^---$/d' -e '/^$/d'; }
container() { of "$1" Deployment ".spec.template.spec.containers[0] | $2"; }

# --- the chart is valid -------------------------------------------------------------------------------
if log=$(scripts/chart.sh lint 2>&1); then pass; else fail "the chart passes helm lint" "$log"; fi
render default
render all --set image.registry=registry.example.com --set config.existingSecret=somfy2mqtt-config \
  --set hostNetwork=true --set httpPort=8080 --set 'extraArgs[0]=-dd' --set-string 'extraArgs[1]=10' --set-string 'extraArgs[2]=20' --set ingress.enabled=true --set persistence.log.enabled=false \
  --set opentelemetry.endpoint=http://otel:4318 --set gpio.pigpioAddr=localhost
render openbao --set openbao.enabled=true --set openbao.config.key=somfy2mqtt --set openbao.otlpHeaders.key=somfy2mqtt \
  --set openbao.trustedCA.key=somfy2mqtt --set openbao.ingressTLS.key=somfy2mqtt/tls --set ingress.enabled=true \
  --set opentelemetry.endpoint=https://otel.example.com
for name in default all openbao; do
  if log=$(yamllint --strict -c validation/yamllint.yaml "$TMP/$name.yaml" 2>&1); then pass
  else fail "every rendered file is valid YAML ($name)" "$log"; fi
done

# --- one pod --------------------------------------------------------------------------------------------
equal "one pod, and never two at once" "1 Recreate" "$(of default Deployment '(.spec.replicas | tostring) + " " + .spec.strategy.type')"

# --- the image of your registry ------------------------------------------------------------------------
equal "the image of the release by default" "somfy2mqtt:dev" "$(container default .image)"
equal "the image comes from your registry" "registry.example.com/somfy2mqtt:dev" "$(container all .image)"
render digest --set image.registry=registry.example.com/ --set image.digest="sha256:$(printf 'a%.0s' {1..64})"
equal "an image by digest" "registry.example.com/somfy2mqtt@sha256:$(printf 'a%.0s' {1..64})" "$(container digest .image)"
render pull --set 'imagePullSecrets[0].name=registry'
equal "a private registry with a pull secret" "registry" "$(of pull Deployment '.spec.template.spec.imagePullSecrets[0].name')"

# --- the config and the rolling codes -------------------------------------------------------------------
equal "helm uninstall keeps the rolling codes" "keep" \
  "$(of default PersistentVolumeClaim 'select(.metadata.name == "s-somfy2mqtt-config") | .metadata.annotations["helm.sh/resource-policy"]')"
equal "the config of a Secret seeds an empty volume" "/opt/somfy/seed/operateShutters.conf somfy2mqtt-config" \
  "$(container all '.env[] | select(.name == "SOMFY_CONFIG_SEED") | .value') $(of all Deployment '.spec.template.spec.volumes[] | select(.name == "seed") | .secret.secretName')"
equal "the config volume is mounted, not the Secret" "/opt/somfy/config" \
  "$(container all '.volumeMounts[] | select(.name == "config") | .mountPath')"
equal "no seed without a Secret" "" "$(container default '.env[] | select(.name == "SOMFY_CONFIG_SEED") | .value')"
render claim --set persistence.config.existingClaim=mine
equal "your own volume for the config" "mine 0" \
  "$(of claim Deployment '.spec.template.spec.volumes[] | select(.name == "config") | .persistentVolumeClaim.claimName') $(of claim PersistentVolumeClaim .metadata.name | grep -c config || true)"
equal "a log without a volume" "{}" "$(of all Deployment '.spec.template.spec.volumes[] | select(.name == "log") | .emptyDir' -o json | tr -d ' \n')"

# --- GPIO, probes ---------------------------------------------------------------------------------------
equal "the network of the host only when asked for" "true ClusterFirstWithHostNet null" \
  "$(of all Deployment '.spec.template.spec | (.hostNetwork | tostring) + " " + .dnsPolicy') $(of default Deployment .spec.template.spec.hostNetwork)"
equal "more options after the -a -m of the image" "-dd 10 20 null" "$(container all '.args | join(" ")') $(container default .args)"
if helm template s "$CHART" --set echo.enabled=true >/dev/null 2>&1; then fail "the chart has no Amazon Echo any more"; else pass; fi
equal "the GPIO of the Pi in Rust by default" "" "$(container default '.env[] | select(.name == "SOMFY_GPIO" or .name == "PIGPIO_ADDR") | .name')"
equal "pigpiod only when asked for" "localhost" "$(container all '.env[] | select(.name == "PIGPIO_ADDR") | .value')"
equal "the probes of the image" "/startupz /livez /readyz" \
  "$(container default '[.startupProbe.httpGet.path, .livenessProbe.httpGet.path, .readinessProbe.httpGet.path] | join(" ")')"
equal "OpenTelemetry knows the pod" "deployment.environment.name=home,k8s.pod.name=\$(POD_NAME),k8s.namespace.name=\$(POD_NAMESPACE)" \
  "$(container all '.env[] | select(.name == "OTEL_RESOURCE_ATTRIBUTES") | .value')"
equal "the web UI behind the Ingress" "s-somfy2mqtt" "$(of all Ingress '.spec.rules[0].http.paths[0].backend.service.name')"

# --- secrets and certificates from OpenBao ---------------------------------------------------------------
equal "OpenBao: a SecretStore with the Kubernetes auth of the ServiceAccount" \
  "https://openbao.openbao.svc:8200 secret v2 kubernetes somfy2mqtt s-somfy2mqtt" \
  "$(of openbao SecretStore '.spec.provider.vault | [.server, .path, .version, .auth.kubernetes.mountPath, .auth.kubernetes.role, .auth.kubernetes.serviceAccountRef.name] | join(" ")')"
equal "the pod runs as that ServiceAccount, without a token of the Kubernetes API" "s-somfy2mqtt false false" \
  "$(of openbao Deployment '.spec.template.spec | .serviceAccountName + " " + (.automountServiceAccountToken | tostring)') $(of openbao ServiceAccount .automountServiceAccountToken)"
equal "the config from OpenBao seeds an empty volume" "/opt/somfy/seed/operateShutters.conf s-somfy2mqtt-openbao" \
  "$(container openbao '.env[] | select(.name == "SOMFY_CONFIG_SEED") | .value') $(of openbao Deployment '.spec.template.spec.volumes[] | select(.name == "seed") | .secret.secretName')"
equal "OpenBao fills one Secret: the config, the OTLP headers and the CAs" "ca.crt=somfy2mqtt operateShutters.conf=somfy2mqtt otlp-headers=somfy2mqtt" \
  "$(of openbao ExternalSecret 'select(.metadata.name == "s-somfy2mqtt-openbao") | [.spec.data[] | .secretKey + "=" + .remoteRef.key] | sort | join(" ")')"
equal "the OTLP headers come from OpenBao" "s-somfy2mqtt-openbao/otlp-headers" \
  "$(container openbao '.env[] | select(.name == "OTEL_EXPORTER_OTLP_HEADERS") | .valueFrom.secretKeyRef | .name + "/" + .key')"
equal "CA certificates from OpenBao are trusted besides those of the image" "/opt/somfy/certs /opt/somfy/certs s-somfy2mqtt-openbao" \
  "$(container openbao '.env[] | select(.name == "SSL_CERT_DIR") | .value') $(container openbao '.volumeMounts[] | select(.name == "certs") | .mountPath') $(of openbao Deployment '.spec.template.spec.volumes[] | select(.name == "certs") | .secret.secretName')"
equal "the certificate of the Ingress comes from OpenBao" "kubernetes.io/tls s-somfy2mqtt-tls" \
  "$(of openbao ExternalSecret 'select(.metadata.name == "s-somfy2mqtt-tls") | .spec.target.template.type') $(of openbao Ingress '.spec.tls[0].secretName')"
render store --set openbao.enabled=true --set openbao.config.key=somfy2mqtt --set openbao.secretStore.create=false \
  --set openbao.secretStore.kind=ClusterSecretStore --set openbao.secretStore.name=openbao
equal "a ClusterSecretStore of your own" "0 ClusterSecretStore/openbao" \
  "$(of store SecretStore .metadata.name | grep -c . || true) $(of store ExternalSecret '.spec.secretStoreRef | .kind + "/" + .name')"
render ca --set trustedCA.existingSecret=my-ca
equal "CA certificates of a Secret of your own" "/opt/somfy/certs my-ca" \
  "$(container ca '.env[] | select(.name == "SSL_CERT_DIR") | .value') $(of ca Deployment '.spec.template.spec.volumes[] | select(.name == "certs") | .secret.secretName')"
equal "no OpenBao by default" "" "$(of default ExternalSecret .metadata.name; of default SecretStore .metadata.name)"
if helm template s "$CHART" --set openbao.enabled=true --set openbao.config.key=x --set config.existingSecret=y >/dev/null 2>&1; then
  fail "the seed of the config comes one way"; else pass; fi
if helm template s "$CHART" --set openbao.enabled=true >/dev/null 2>&1; then fail "OpenBao without a key is refused"; else pass; fi

# --- the NetworkPolicy ----------------------------------------------------------------------------------
equal "a default NetworkPolicy lets in only the web UI" "Ingress,Egress http" \
  "$(of default NetworkPolicy '(.spec.policyTypes | join(",")) + " " + ([.spec.ingress[].ports[].port] | join(","))')"
equal "the NetworkPolicy lets out DNS, MQTT, the OTLP collector and pigpiod" "53,53 1883,8883,4318,8888" \
  "$(of all NetworkPolicy '[.spec.egress[] | [.ports[].port] | join(",")] | join(" ")')"
equal "DNS only to CoreDNS" "kube-system" "$(of default NetworkPolicy '.spec.egress[0].to[0].namespaceSelector.matchLabels["kubernetes.io/metadata.name"]')"
equal "the port of an https collector without a port is 443" "1883,8883,443" "$(of openbao NetworkPolicy '[.spec.egress[1].ports[].port] | join(",")')"
render np --set 'networkPolicy.ingressFrom[0].namespaceSelector.matchLabels.name=ingress' --set 'networkPolicy.extraEgressPorts[0]=8889'
equal "only the Ingress controller may open the web UI" "ingress" "$(of np NetworkPolicy '.spec.ingress[0].from[0].namespaceSelector.matchLabels.name')"
equal "more ports out, such as rgpiod of a GPIOHost" "1883,8883,8889" "$(of np NetworkPolicy '[.spec.egress[1].ports[].port] | join(",")')"
render nonp --set networkPolicy.enabled=false
equal "the NetworkPolicy can be turned off" "" "$(of nonp NetworkPolicy .metadata.name)"

# --- nonroot, like the Docker Hardened Images (ADR-20) -------------------------------------------------
equal "the pod runs as nonroot, like the DHI images" "true 65532 65532 65532" \
  "$(of default Deployment '.spec.template.spec.securityContext | [.runAsNonRoot, .runAsUser, .runAsGroup, .fsGroup] | map(tostring) | join(" ")')"
equal "the gpio group of the node" "997" "$(of default Deployment '.spec.template.spec.securityContext.supplementalGroups | map(tostring) | join(",")')"
equal "port 80 without root: unprivileged ports in the pod" "net.ipv4.ip_unprivileged_port_start=0" \
  "$(of default Deployment '.spec.template.spec.securityContext.sysctls[] | .name + "=" + .value')"
equal "a read-only root filesystem, with /tmp and /run/lock in memory" "true /tmp /run/lock" \
  "$(container default '.securityContext.readOnlyRootFilesystem') $(container default '[.volumeMounts[] | select(.name == "tmp" or .name == "lock") | .mountPath] | join(" ")')"
equal "no /dev of the node mounted: privileged gives the devices" "" "$(container default '.volumeMounts[] | select(.mountPath == "/dev") | .name')"
if helm template s "$CHART" --set hostNetwork=true >/dev/null 2>&1; then fail "the network of the host with port 80 needs root"; else pass; fi
equal "the network of the host on a port of 1024 or more, without the sysctl" "null" \
  "$(helm template s "$CHART" --set hostNetwork=true --set httpPort=8080 | yq 'select(.kind == "Deployment") | .spec.template.spec.securityContext.sysctls')"

# --- the schema of the values ---------------------------------------------------------------------------
if helm template s "$CHART" --set unknown=1 >/dev/null 2>&1; then fail "the schema refuses an unknown value"; else pass; fi
if helm template s "$CHART" --set persistence.config.enabled=false >/dev/null 2>&1; then
  fail "the config volume cannot be turned off"; else pass; fi

# --- a release ------------------------------------------------------------------------------------------
if out=$(IMAGE_REPOSITORY=registry.example.com/me/somfy2mqtt scripts/chart.sh package 2026.12.0 "$TMP/dist" 2>&1); then pass
else fail "package a release" "$out"; fi
helm template s "$TMP/dist/somfy2mqtt-2026.12.0.tgz" > "$TMP/release.yaml" 2>/dev/null || true
equal "a release package points at its image" "registry.example.com/me/somfy2mqtt:2026.12.0" "$(container release .image)"
equal "the chart of a release has its version, also as appVersion" "2026.12.0 2026.12.0" \
  "$(helm show chart "$TMP/dist/somfy2mqtt-2026.12.0.tgz" | yq '.version + " " + .appVersion')"
if scripts/chart.sh package 202612.1 "$TMP/dist" >/dev/null 2>&1; then fail "a version that is no release version is refused"; else pass; fi

mkdir "$TMP/bin"
cat > "$TMP/bin/helm" <<EOF
#!/bin/bash
if [ "\$1" = push ]; then echo "helm \$*" >> "$TMP/calls"; exit 0; fi
exec $(command -v helm) "\$@"
EOF
chmod +x "$TMP/bin/helm"
PATH=$TMP/bin:$PATH IMAGE_REPOSITORY=registry.example.com/me/somfy2mqtt CHART_REPOSITORY='' \
  scripts/chart.sh push 2026.12.0 "$TMP/dist" >/dev/null 2>&1 || true
equal "the chart goes next to the image, in /charts" "helm push $TMP/dist/somfy2mqtt-2026.12.0.tgz oci://registry.example.com/me/charts" \
  "$(cat "$TMP/calls" 2>/dev/null)"

[ "$failed" = 0 ] || { echo "$failed of $count chart tests failed" >&2; exit 1; }
echo "OK    $count chart tests"
