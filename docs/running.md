# Running it

## Containers and Kubernetes

- `Containerfile` builds a distroless image (no shell, package manager, libc or compiler) from Alpine, with a static binary, for
  `linux/amd64`, `linux/arm64` and `linux/arm/v7` (every Pi 2 to 5, also with the 32-bit OS); it runs as nonroot (`65532:65532`),
  like the Docker Hardened Images (ADR-20).
  - The local GPIO needs the group of `/dev/gpiochip*` on the Pi: `SOMFY_GPIO_GID` in `.env` (`stat -c %g /dev/gpiochip0`).
  - The data folders belong to 65532: `sudo chown -R 65532:65532 /srv/docker/data/somfy2mqtt` once, also for an installation
    of the root image. somfy2mqtt does not start when it cannot write its config, because of the rolling codes.
  - Without root there is no real-time priority while sending (ADR-15). When frames go wrong on a busy Pi: `user: "0:0"`
    in `compose.yaml`, or `SOMFY_GPIO=pigpio`.
  - `task image:build -- somfy2mqtt:dev armv7` builds the image of a Pi 2 on any machine, without emulation.
- `tests/container-structure-test.yaml` checks it. `compose.yaml` runs it with Docker or Podman (`docker compose up -d --build`,
  settings in `.env`), the Helm chart `charts/somfy2mqtt` on Kubernetes (k3s on the Pi, [below](#kubernetes)). The image has
  only the binary: it drives the GPIO of every Pi itself, through `/dev/gpiochip*` (ADR-15).
- `.dockerignore` is an allowlist: `operateShutters.conf` (credentials) never reaches a build context.
- The log is on the console (`docker logs`, `kubectl logs`) and in `/opt/somfy/log`; `LogLevel` in the config or
  `SOMFY_LOG_LEVEL` sets the level (ADR-26). A change of the config reloads the service within some seconds (ADR-27).
- The config is seeded from `defaultConfig.conf` in `/opt/somfy/config`; logs go to `/opt/somfy/log`. An empty volume (Kubernetes)
  gets the copy in `SOMFY_CONFIG_SEED` (`/opt/somfy/operateShutters.seed.conf`) when it has no config yet.
- From your own registry: `IMAGE_REPOSITORY` and `IMAGE_TAG` in `.env` make `compose.yaml` run that image
  (`docker compose pull && docker compose up -d --no-build`).

## Kubernetes

The chart `charts/somfy2mqtt` (ADR-16) runs one pod on the Pi with the transmitter. Every release has it, for the image of that
release: in the GitHub release (`somfy2mqtt-<version>.0.tgz`) and in `oci://CHART_REPOSITORY`.

```sh
kubectl label node <pi> somfy2mqtt/rf=true
kubectl create secret generic somfy2mqtt-config --from-file=operateShutters.conf     # optional: your config, with the password
helm install somfy2mqtt oci://ghcr.io/<owner>/charts/somfy2mqtt --version 202612.0.0 \
  --set config.existingSecret=somfy2mqtt-config --set timezone=Europe/Amsterdam
helm install somfy2mqtt charts/somfy2mqtt --set image.registry=artifact.example.com/docker   # from this repository
```

| Value | Default | What |
| --- | --- | --- |
| `image.registry`, `image.repository`, `image.tag`, `image.digest` | the image of the release | your own registry, or a digest |
| `imagePullSecrets` | none | for a private registry |
| `config.existingSecret`, `config.key` | none, `operateShutters.conf` | the seed of an empty config volume |
| `persistence.config.*`, `persistence.log.*` | 16Mi, 64Mi | the volumes; the config one cannot be turned off and stays after `helm uninstall` |
| `nodeSelector` | `somfy2mqtt/rf: "true"` | the node with the transmitter |
| `hostNetwork` | false | the network of the host, such as for a pigpiod on the node |
| `gpio.mode`, `gpio.pigpioAddr`, `gpio.pigpioPort` | the GPIO in Rust | `pigpio` or `none` (UC-7) |
| `opentelemetry.endpoint` | off | OTLP export, with the pod and namespace as attributes |
| `ingress.*`, `service.*` | ClusterIP, no Ingress | the web UI; it has no login |
| `trustedCA.existingSecret` | none | more CA certificates to trust (`SSL_CERT_DIR`), such as of a private OTLP collector |
| `openbao.*` | off | secrets and certificates from OpenBao ([below](#secrets-and-certificates-from-openbao)) |
| `networkPolicy.*` | on | only the traffic it needs ([below](#network-policy)) |

All values, with comments: `charts/somfy2mqtt/values.yaml`. `values.schema.json` refuses values it does not know.

- The config volume holds the rolling codes. A new Secret changes nothing once the volume has a config: change it in the web
  UI, or delete the file in the volume to seed it again. After `helm uninstall`, delete the PVC `<release>-somfy2mqtt-config`
  only when the shutters are paired again.
- Without Helm: `helm template somfy2mqtt charts/somfy2mqtt [--set ...] > somfy2mqtt.yaml` and `kubectl apply -f`.

### Secrets and certificates from OpenBao

With the [External Secrets Operator](https://external-secrets.io) in the cluster, the chart takes them from OpenBao (or Vault),
with the Kubernetes auth of OpenBao (ADR-17). In OpenBao, a role for the ServiceAccount of the release:

```sh
bao write auth/kubernetes/role/somfy2mqtt bound_service_account_names=somfy2mqtt \
  bound_service_account_namespaces=home policies=somfy2mqtt ttl=1h
bao kv put secret/somfy2mqtt operateShutters.conf=@operateShutters.conf otlp-headers="Authorization=Bearer ..." ca.crt=@ca.crt
helm install somfy2mqtt charts/somfy2mqtt --namespace home --set openbao.enabled=true \
  --set openbao.secretStore.server=https://openbao.openbao.svc:8200 \
  --set openbao.config.key=somfy2mqtt --set openbao.otlpHeaders.key=somfy2mqtt --set openbao.trustedCA.key=somfy2mqtt
```

| Value | In the pod |
| --- | --- |
| `openbao.config.key` (property `operateShutters.conf`) | the seed of an empty config volume, as `config.existingSecret` |
| `openbao.otlpHeaders.key` (property `otlp-headers`) | `OTEL_EXPORTER_OTLP_HEADERS` |
| `openbao.trustedCA.key` (property `ca.crt`) | CA certificates in `SSL_CERT_DIR`, trusted next to those of the image |
| `openbao.ingressTLS.key` (`tls.crt`, `tls.key`) | the TLS Secret of the Ingress |

`openbao.secretStore.create=false` with the `name` and `kind` of a `SecretStore` or `ClusterSecretStore` uses one that is already
there. The pod starts once the operator made the Secret. A new value reaches the pod at its next start (`kubectl rollout restart
deployment/somfy2mqtt`); the config only when the volume has none yet, as it holds the rolling codes.

### Network policy

On by default (ADR-18): in, only the HTTP port; out, only DNS to CoreDNS (`networkPolicy.dnsNamespace`), the MQTT ports
(`networkPolicy.mqttPorts`, 1883 and 8883), the port of `opentelemetry.endpoint` and of a pigpiod. `networkPolicy.ingressFrom`
and `networkPolicy.egressTo` narrow them to some peers, such as the namespace of the Ingress controller. A `GPIOHost` in the
config needs its port in `networkPolicy.extraEgressPorts` (8888 pigpiod, 8889 rgpiod). With `hostNetwork` the pod has the network of
the host, and no NetworkPolicy applies to it.

## Health probes

Served by the web server (`-auto`), without password:

| Endpoint | 200 when |
| --- | --- |
| `/startupz` | start-up finished: config, GPIO, services, web server bound |
| `/livez` (`/healthz`) | every service thread (scheduler, MQTT, receiver) keeps beating |
| `/readyz` | started, live, and the required dependencies are up (the MQTT broker with `-mqtt`) |

Failing probes answer 503; the JSON body names the component and why. External outages (broker down, remote Pi unreachable)
never fail liveness, so they do not cause restarts. `somfy2mqtt -healthcheck [startup|live|ready]` asks a running instance and
sets the exit code; the `HEALTHCHECK` of the image uses it, as there is no shell or curl in the image.

## OpenTelemetry

With the default `otel` feature, metrics, traces and logs can be exported over OTLP/HTTP (protobuf or JSON) to an OpenTelemetry
Collector, Grafana Alloy, Jaeger, SigNoz and others. Turn it on in `[OpenTelemetry]` (see `defaultConfig.conf`) or with the
standard variables:

```sh
OTEL_EXPORTER_OTLP_ENDPOINT=http://collector:4318 somfy2mqtt -auto -mqtt
```

`OTEL_SDK_DISABLED`, `OTEL_EXPORTER_OTLP_{,METRICS_,TRACES_,LOGS_}ENDPOINT`, `OTEL_EXPORTER_OTLP_PROTOCOL`,
`OTEL_EXPORTER_OTLP_HEADERS`, `OTEL_EXPORTER_OTLP_TIMEOUT`, `OTEL_SERVICE_NAME`, `OTEL_RESOURCE_ATTRIBUTES`,
`OTEL_METRIC_EXPORT_INTERVAL` and `OTEL_{METRICS,TRACES,LOGS}_EXPORTER=none` win over the config file.

- **Metrics:** `somfy.commands` / `somfy.command.errors` (by `source`: web, mqtt, schedule, cli; and `command`),
  `somfy.rf.frames`, `somfy.rf.transmit.duration`, `somfy.receiver.presses`, `somfy.http.requests`, `somfy.mqtt.messages`; gauges
  `somfy.shutter.position`, `somfy.shutter.movement`, `somfy.component.alive`, `somfy.component.ready`, `somfy.started`.
- **Traces:** a span per command (`GET /cmd/up`, `mqtt open`, `schedule up`, `cli up`) with a child `rf.transmit`
  span, and `rf.receive` per press of a physical remote.
- **Logs:** the log records of this application (the log file is still written).

gRPC is not supported (use port 4318). `https://` endpoints need the `otel-tls` feature (`CARGO_FEATURES=otel-tls` in `.env`); a
local collector over `http://` needs neither. `--no-default-features` builds without OpenTelemetry.
