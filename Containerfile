# syntax=docker/dockerfile:1
#
# somfy2mqtt (Rust) container image, for every Raspberry Pi 2 to 5 and for PCs (ADR-20):
#   linux/arm/v7   Raspberry Pi OS 32-bit: Pi 2, 3, 4, 5
#   linux/arm64    Raspberry Pi OS 64-bit: Pi 3, 4, 5 (and Pi 2 v1.2)
#   linux/amd64    PCs, with the GPIO of a Pi through GPIOHost
#
# Built on Alpine, from docker.io (REGISTRY_DOCKER_IO, a mirror in .env), pinned by digest: the ARG defaults below are the
# values of versions.env (task versions:update writes both; task validate -- versions checks them). The binary is static
# (musl), compiled on the platform of the build machine for the one of the image, so no stage runs code of the target
# platform: an arm/v7 image builds on any machine, without emulation. The final stage is distroless, made from scratch:
# the binary, CA certificates, time zones and a user database; no shell, package manager, libc or compiler. It runs as
# nonroot (65532:65532), as the Docker Hardened Images do. Health check and entrypoint use the binary itself.
# A release is one multi-arch image (scripts/image.sh release, ADR-23), with an SBOM (the crates of the binary, by cargo
# auditable, and the two Alpine packages of the image), provenance, and a signed VEX of vex.json.
#
# Everything the build downloads can come from your own artifact registry (.env, ADR-6):
#   REGISTRY_DOCKER_IO     the base images
#   ALPINE_MIRROR          the Alpine packages: replaces https://dl-cdn.alpinelinux.org (it has /alpine below it)
#   CARGO_REGISTRY_MIRROR  the crates: replaces crates.io, such as sparse+https://artifact.example.com/cargo/index/
#   RUSTUP_DIST_SERVER     the Rust standard library of the target (rustup)
# The CA certificates of certs/ca are trusted for those downloads, and by the image (an OTLP collector with a private CA).
#
#   task image:build -- [tag] [arch]        scripts/image.sh: with the settings of .env; default: this machine
#   task test:container                     tests/container.sh: structure test, probes, graceful stop
#   docker buildx build -f Containerfile --platform linux/arm/v7 --build-arg CARGO_FEATURES=otel-tls -t somfy2mqtt .
#
# Layout (matches compose.yaml):
#   /opt/somfy/somfy2mqtt   application
#   /opt/somfy/html         web UI
#   /opt/somfy/config       operateShutters.conf (seeded from defaultConfig.conf), owned by 65532
#   /opt/somfy/log          log files, owned by 65532
#
# The local GPIO (/dev/gpiochip*, and /dev/spidev* for a CC1101) needs the group of those devices on the host:
# docker run --group-add "$(stat -c %g /dev/gpiochip0)", or supplementalGroups on Kubernetes. Port 80 works because Docker
# and the chart allow unprivileged ports (net.ipv4.ip_unprivileged_port_start=0). Without root there is no real-time
# priority while sending (ADR-15): with problems, run it as 0:0 or use SOMFY_GPIO=pigpio.

ARG REGISTRY_DOCKER_IO=docker.io
ARG BASE_RUST=library/rust:1.100.1-alpine3.23@sha256:3157e5819a3f58357087727fe303b55d8a135258d965fc99ad6060f33dd870c3
ARG BASE_ALPINE=library/alpine:3.23@sha256:469c9ea410b9215eaee7976ba6c0639039b444be8e5d638f7abbada189971eb2

# ── 1. Build the application, on the build platform ─────────────────────────
FROM --platform=$BUILDPLATFORM ${REGISTRY_DOCKER_IO}/${BASE_RUST} AS build
SHELL ["/bin/sh", "-euo", "pipefail", "-c"]
# own CAs, for a registry with a private certificate; then the Alpine mirror
COPY certs/ca/ /usr/local/share/ca-certificates/
ARG ALPINE_MIRROR=""
RUN rm -f /usr/local/share/ca-certificates/README.md \
    && cat /usr/local/share/ca-certificates/* >> /etc/ssl/certs/ca-certificates.crt 2>/dev/null || true
RUN if [ -n "$ALPINE_MIRROR" ]; then sed -i "s#https://dl-cdn.alpinelinux.org#${ALPINE_MIRROR%/}#g" /etc/apk/repositories; fi \
    # clang, lld and cmake: the C of a feature such as otel-tls (aws-lc-sys), for another platform
    && apk add --no-cache clang lld llvm cmake make
# cargo auditable puts the crates of the binary into the binary, for the SBOM (ADR-23); for the machine that builds
ARG GITHUB_MIRROR=https://github.com
ARG CARGO_AUDITABLE=v0.7.8
ARG CARGO_AUDITABLE_SHA256_X86_64=6de0005fc0d414551da45d679bca258565d521ff8ee51c9da10ceed6b957a033
ARG CARGO_AUDITABLE_SHA256_AARCH64=3a84e9242f1309e519e7eeb941e08c7857ca62ce663913c222a73481120461a5
RUN arch=$(uname -m) \
    && case $arch in x86_64) sum=$CARGO_AUDITABLE_SHA256_X86_64 ;; aarch64) sum=$CARGO_AUDITABLE_SHA256_AARCH64 ;; \
         *) echo "no cargo auditable for a $arch machine"; exit 1 ;; esac \
    && name=cargo-auditable-$arch-unknown-linux-musl \
    && wget -q -O "/tmp/$name.tar.xz" "${GITHUB_MIRROR%/}/rust-secure-code/cargo-auditable/releases/download/$CARGO_AUDITABLE/$name.tar.xz" \
    && printf '%s  %s\n' "$sum" "/tmp/$name.tar.xz" > /tmp/sha256sum && sha256sum -c /tmp/sha256sum \
    && tar -xJf "/tmp/$name.tar.xz" -C /usr/local/bin --strip-components=1 "$name/cargo-auditable" \
    && rm "/tmp/$name.tar.xz" /tmp/sha256sum
ARG CARGO_REGISTRY_MIRROR=""
RUN if [ -n "$CARGO_REGISTRY_MIRROR" ]; then \
      printf '[source.crates-io]\nreplace-with = "mirror"\n\n[source.mirror]\nregistry = "%s"\n' "$CARGO_REGISTRY_MIRROR" \
        >> "$CARGO_HOME/config.toml"; \
    fi
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY src ./src
COPY defaultConfig.conf ./
COPY --chmod=0755 scripts/image-build.sh /usr/local/bin/image-build.sh
# Extra cargo features, e.g. "otel-tls" for an https:// OTLP endpoint.
ARG CARGO_FEATURES=""
ARG RUSTUP_DIST_SERVER=""
ARG TARGETARCH
ARG TARGETVARIANT
RUN --mount=type=cache,target=/usr/local/cargo/registry,sharing=locked \
    --mount=type=cache,target=/src/target,id=somfy2mqtt-target-${TARGETARCH}${TARGETVARIANT},sharing=locked \
    image-build.sh

# ── 2. Root filesystem for the distroless runtime, on the build platform ────
# Only files: CA certificates, time zones, the users, and the folders of the app.
FROM --platform=$BUILDPLATFORM ${REGISTRY_DOCKER_IO}/${BASE_ALPINE} AS rootfs
SHELL ["/bin/sh", "-euo", "pipefail", "-c"]
COPY certs/ca/ /usr/local/share/ca-certificates/
ARG ALPINE_MIRROR=""
RUN rm -f /usr/local/share/ca-certificates/README.md \
    && { cat /usr/local/share/ca-certificates/* >> /etc/ssl/certs/ca-certificates.crt 2>/dev/null || true; } \
    && if [ -n "$ALPINE_MIRROR" ]; then sed -i "s#https://dl-cdn.alpinelinux.org#${ALPINE_MIRROR%/}#g" /etc/apk/repositories; fi

COPY defaultConfig.conf /tmp/defaultConfig.conf
WORKDIR /rootfs
# The Alpine packages of the image, for its platform, and nothing else: ca-certificates-bundle and tzdata, which have no
# dependencies and no scripts. Their database lib/apk/db/installed stays, so that the SBOM (and a scanner such as Trivy,
# with etc/os-release) lists exactly what is in the image (ADR-23). The own CAs of certs/ca go into the bundle.
ARG TARGETARCH
ARG TARGETVARIANT
RUN case "$TARGETARCH/$TARGETVARIANT" in amd64/*) arch=x86_64 ;; arm64/*) arch=aarch64 ;; arm/v7) arch=armv7 ;; \
      *) echo "no image for linux/$TARGETARCH/$TARGETVARIANT"; exit 1 ;; esac \
    && apk --root /rootfs --arch "$arch" --initdb --keys-dir "/usr/share/apk/keys/$arch" \
         --repositories-file /etc/apk/repositories --no-cache --no-scripts --quiet add ca-certificates-bundle tzdata \
    && if [ "$(grep -c '^P:' lib/apk/db/installed)" != 2 ] || ! grep -qx 'P:ca-certificates-bundle' lib/apk/db/installed \
         || ! grep -qx 'P:tzdata' lib/apk/db/installed; then echo "other packages than wanted:"; grep '^P:' lib/apk/db/installed; exit 1; fi \
    && rm -rf etc/apk etc/ssl1.1 var/log lib/apk/db/scripts.tar.gz lib/apk/db/triggers \
    && { cat /usr/local/share/ca-certificates/* >> etc/ssl/certs/ca-certificates.crt 2>/dev/null || true; } \
    && cp /etc/os-release etc/os-release
# The users as in the Docker Hardened Images: root, and nonroot (65532) that runs the app. Writable: /tmp, /run/lock
# (the single-instance lock, /var/lock), the config and the log; the config only for its owner (the MQTT password).
RUN mkdir -p etc/ssl/certs usr/share home/nonroot tmp run/lock var opt/somfy/config opt/somfy/log \
    && printf 'root:x:0:0:root:/root:/sbin/nologin\nnonroot:x:65532:65532:nonroot:/home/nonroot:/sbin/nologin\n' > etc/passwd \
    && printf 'root:x:0:\nnonroot:x:65532:\n' > etc/group \
    && ln -s ../run/lock var/lock && ln -s ../run var/run \
    && chmod 1777 tmp run/lock \
    && sed 's#^LogLocation = .*#LogLocation = /opt/somfy/log/#' /tmp/defaultConfig.conf > opt/somfy/operateShutters.seed.conf \
    && cp opt/somfy/operateShutters.seed.conf opt/somfy/config/operateShutters.conf \
    && chmod 0600 opt/somfy/config/operateShutters.conf \
    && chown -R 65532:65532 home/nonroot opt/somfy/config opt/somfy/log

# ── 3. Runtime: distroless, nonroot ──────────────────────────────────────────
FROM scratch AS runtime

COPY --from=rootfs /rootfs/ /
COPY --from=build /out/somfy2mqtt /opt/somfy/somfy2mqtt

ENV PATH="/opt/somfy" \
    SSL_CERT_FILE=/etc/ssl/certs/ca-certificates.crt \
    CONFIG=/opt/somfy/config/operateShutters.conf \
    SOMFY_CONFIG_SEED=/opt/somfy/operateShutters.seed.conf \
    SOMFY_HTML_DIR=/opt/somfy/html

WORKDIR /opt/somfy
COPY defaultConfig.conf ./
COPY html ./html

VOLUME ["/opt/somfy/config", "/opt/somfy/log"]
EXPOSE 80

USER 65532:65532

# SIGTERM is handled: MQTT publishes "offline", positions are saved and
# OpenTelemetry data is flushed.
STOPSIGNAL SIGTERM

# Liveness: a hung service thread makes the container unhealthy; an
# unreachable MQTT broker does not (that is readiness: -healthcheck ready,
# or GET /readyz). Kubernetes uses /startupz, /livez and /readyz directly.
HEALTHCHECK --interval=30s --timeout=10s --start-period=30s --retries=3 \
    CMD ["/opt/somfy/somfy2mqtt", "-healthcheck", "live"]

ENTRYPOINT ["/opt/somfy/somfy2mqtt", "-a", "-m"]
