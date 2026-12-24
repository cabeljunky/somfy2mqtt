# Decisions

The choices behind this repository (architecture decision records, ADR): why it is like this, and what else was possible. The
[use cases](use-cases.md) have the requirements.

Follow these in every change. To choose something else, add a new ADR at the end, and write "Replaced by ADR-n" at the status of
the old one. Do not rewrite an old one, so that the reason stays known.

## ADR-1: A drop-in replacement for the Python version

Status: accepted; Amazon Echo is replaced by ADR-19

- **Why:** there are installations of Pi-Somfy (`operateShutters.py`). Their shutters are paired with the rolling codes in
  `operateShutters.conf`, and Home Assistant knows them by their MQTT topics.
- **Choice:** the same command-line options, the same `operateShutters.conf`, the same web UI and REST API, the same MQTT topics and
  Home Assistant discovery. Rolling codes carry over. The Home Assistant custom component stays in Python, in the original project.
- **Other options:** a new configuration format with a converter; a new API (Home Assistant and the component would break).
- **Result:** some old choices stay, such as the config format of Python's configparser. Differences are listed in the README.

## ADR-2: One Rust binary, that talks to the GPIO itself

Status: accepted; the local Pi 1-4 is replaced by ADR-15

- **Why:** the Python version needs Python, its packages and the pigpio C library, and uses one thread per part.
- **Choice:** one binary on tokio. A Raspberry Pi 1-4 sends through `pigpiod` over its socket, so the waveforms keep their timing
  (DMA) without the C library. A Raspberry Pi 5 uses the GPIO character device (`/dev/gpiochip*`) directly. `GPIOHost` uses
  `pigpiod` or `rgpiod` on another Pi. Without GPIO (a Mac, CI, `SOMFY_GPIO=none`) commands are logged and nothing is sent.
- **Other options:** bindings to the pigpio C library (the crates are old, and it cannot run in a container without it); only the
  character device on every Pi (software timing, less exact on a busy Pi 1-4); a Rust copy of `pigpiod` (none exists).
- **Result:** a Pi 1-4 still needs `pigpiod`; the container image has it. The tests use fakes of the GPIO and of the radio.

## ADR-3: A distroless container image, built from scratch

Status: accepted; without `pigpiod` since ADR-15; the base (Debian), the platforms and the user (root) are replaced by ADR-20

- **Why:** the image runs privileged on a machine in the house, so it should have as little as possible in it.
- **Choice:** the `Containerfile` copies only the binary, `pigpiod`, the libraries that `ldd` names, CA certificates and time zones
  into an empty image: no shell, package manager or compiler. The health check and the entrypoint are the binary itself.
  `tests/container.sh` checks the files (container-structure-test), starts it, and stops it.
- **Other options:** a Debian image (a shell and packages that nobody uses); a distroless image of Google (no `pigpiod`, and other
  libraries than the build).
- **Result:** no `docker exec sh` for debugging; use `-healthcheck` and the logs. A library that `pigpiod` loads at run time must be
  added by hand.

## ADR-4: Probes for start, liveness and readiness

Status: accepted

- **Why:** Kubernetes and Docker restart what is not live. A broker that is down is no reason for a restart.
- **Choice:** `/startupz`, `/livez` (`/healthz`) and `/readyz` on the web server, and `somfy2mqtt -healthcheck [startup|live|ready]`
  for an image without curl. Live: every part of the service sends heartbeats. Ready: also the MQTT broker, when MQTT is on.
- **Other options:** one health endpoint (a broker that is down would restart the service again and again).
- **Result:** every new part registers with `Health`, and says whether it is needed to be ready.

## ADR-5: OpenTelemetry over OTLP/HTTP, optional

Status: accepted

- **Why:** to see what the shutters did, and why, in the tools that the house already uses (Grafana, an OpenTelemetry Collector).
- **Choice:** metrics, traces and logs over OTLP/HTTP (protobuf or JSON), in the cargo feature `otel` (on by default), off until
  `[OpenTelemetry]` or `OTEL_EXPORTER_OTLP_ENDPOINT` turns it on. `https://` needs the feature `otel-tls`.
- **Other options:** gRPC (a larger binary); Prometheus only (no traces or logs).
- **Result:** the attributes have few values (no shutter ids in a name), so that the metrics stay small.

## ADR-6: Every download can come from your own registry

Status: accepted

- **Why:** some networks have their own registry or no internet.
- **Choice:** one setting per public registry in `.env` (`REGISTRY_DOCKER_IO`, `REGISTRY_DHI_IO`), with the same names as in the
  other repositories of the platform, and `GITHUB_MIRROR` for the tools and pigpio.
- **Result:** one `.env` can be used in all the repositories.

## ADR-7: Bash scripts, started by Task, tested with fakes

Status: accepted

- **Why:** the build is calling other programs. It has to run on a Mac, in the devcontainer and in GitHub Actions.
- **Choice:** scripts in `scripts/`; `Taskfile.yml` only starts them. Unit tests replace `cargo`, `curl`, `crane`, `docker` and `uname` by
  fakes, so they take seconds. The Rust code has its tests next to the code (`cargo test`); a container test starts the real image.
- **Other options:** only testing in GitHub Actions (slow); `cargo xtask` (the tools are not Rust programs).
- **Result:** the fakes do not notice when Docker or GitHub change. The container test and the build in GitHub Actions do.

## ADR-8: Pin every version, and let GitHub suggest updates

Status: accepted

- **Why:** a build must not change by itself, but old versions are a risk.
- **Choice:** `rust-toolchain.toml`, `versions.env` (base images by digest, pigpio by commit), `scripts/tools.txt` with checksums and
  `Cargo.lock`. Every week a workflow opens a pull request; Dependabot does the GitHub Actions and the crates.
- **Result:** someone has to look at the pull requests. The Containerfile has the same pins as defaults, and a check sees that they agree.

## ADR-9: The devcontainer uses a Docker Hardened Image, and builds the binaries

Status: accepted

- **Why:** everybody needs the same tools, on a base with few vulnerabilities, and the Raspberry Pi binaries need linkers that a Mac
  does not have.
- **Choice:** a hardened Debian image, with the tools of `scripts/tools.txt`, the Rust of `rust-toolchain.toml` and the linkers of both
  Raspberry Pi OS variants, in `.devcontainer/compose.yaml`. `task build` runs in it, also from outside (`scripts/devcontainer.sh`), and so does
  GitHub Actions. Its builds are in `target/linux`, apart from those of the computer. It uses the Docker of your computer.
- **Other options:** `cross` (an image per target, and Docker in Docker); Docker in the container (needs more rights and has its own
  storage).
- **Result:** you need a login for `dhi.io`, or a mirror; GitHub Actions too (`DHI_USERNAME`, `DHI_TOKEN`).

## ADR-10: GPL v3, like the original

Status: accepted; the fauxmo part is gone with ADR-19

- **Why:** this is a port of Pi-Somfy, which is under the GNU GPL v3.
- **Choice:** the same licence ([LICENSE](../LICENSE)). The Alexa part comes from fauxmo (MIT); its notice stays in `src/alexa.rs`.
- **Result:** the repository can be public. Do not copy code into it from private repositories of the platform: write it again.

## ADR-11: The architecture is a CALM model, and the pages are made from it

Status: accepted

- **Why:** drawings made by hand are soon wrong, and nothing can check them.
- **Choice:** one model in FINOS CALM in `docs/calm`, checked by its schemas. `docs/tooling` makes the pages, the same way as in the
  other repositories of the platform. They are in Git, so that everybody can read them on GitHub.
- **Other options:** only Mermaid in Markdown (nothing checks that the diagrams agree with each other).
- **Result:** a change of a part, connection or flow also changes the model. Making the pages needs Docker.

## ADR-12: Rulesets in Git protect main, and a workflow checks the names

Status: accepted; the import by hand is replaced by ADR-22

- **Why:** every merge to `main` is a release (ADR-13) that runs in houses. It has to be reviewed and tested, and its name has to
  say what it is.
- **Choice:** rulesets of GitHub, kept in `.github/rulesets` so that they are reviewed like code, the same as in the other
  repositories. `main`: a pull request, one review, all checks, an up-to-date branch, squash merges only, linear history and signed
  commits; admins may skip the review. Release tags: only GitHub Actions makes them. Names follow Conventional Commits, checked by
  `tests/names.sh` in a workflow of its own. The ruleset requires one job `checks` that waits for all builds; a pull request that
  only changes the documentation skips them.
- **Other options:** classic branch protection (not in a file); a path filter on the workflow (a required check that never runs
  blocks the merge).
- **Result:** the files have to be imported by hand after a change. A new job in the build has to be in the `needs` of `checks`.

## ADR-13: Every merge to main is a release, with the version yyyymm-index

Status: accepted; the form of the version is replaced by ADR-14, the publishing of the image by ADR-21

- **Why:** a tag by hand is forgotten, and a release has to come from code that was reviewed and tested (ADR-12).
- **Choice:** as in all repositories of the platform: GitHub Actions chooses the version `yyyymm-index` (`scripts/version.sh`) and makes
  the tag and the release, with the binaries and their checksums, only after all builds and tests. With `IMAGE_REPOSITORY`, the
  container image gets the same version. The index starts at 1 in every month.
- **Other options:** semantic versions (`Cargo.toml` has one, but nobody keeps it up to date by hand).
- **Result:** the version of a release says when, not what changed: the release notes say that. A change of only the
  documentation is a release too.

## ADR-14: The version is yyyymm.index, and the index starts at 0

Status: accepted; the form `yyyymm.index` is replaced by ADR-30

- **Why:** asked for by the maintainer: a dot between the month and the index, in place of the dash of ADR-13, and the first release
  of a month has index 0.
- **Choice:** `scripts/version.sh` gives `yyyymm.index`: `202612.0`, then `202612.1`; the ruleset protects the tags `yyyymm.*`. The
  rest of ADR-13 stays: a release for every merge, made by GitHub Actions after all builds and tests.
- **Other options:** keep `yyyymm-index` from 1, the same as the other repositories of the platform.
- **Result:** the tags differ from the other repositories. A container tag has the same version: `202612.0`, `202612.0-arm64`.
  Tags with a dash do not count for the next index; there were no releases yet.

## ADR-15: Every local Pi uses the GPIO character device, in Rust

Status: accepted

- **Why:** asked for by the maintainer: the GPIO in Rust, without the C daemon `pigpiod`. It had to be built from source for the
  container image, and pinned and updated apart from the rest.
- **Choice:** the GPIO character device (`/dev/gpiochip*`, crate `gpiocdev`) on every local Pi, 1 to 5, as before only on the Pi 5. The
  header chip is found by its label (`pinctrl-rp1`, `pinctrl-bcm2711`, `pinctrl-bcm2835`). The waveform is timed in software; while a
  frame is sent the thread has real-time priority (SCHED_FIFO 40) when the process may have it (root, or CAP_SYS_NICE).
  `pigpiod` stays possible when asked for: `SOMFY_GPIO=pigpio`, `PIGPIO_ADDR` / `PIGPIO_PORT`, or `GPIOHost`. The container image has no
  `pigpiod` any more, and `versions.env` no pigpio.
- **Other options:** `pigpiod` on a Pi 1-4 (ADR-2: timing by DMA, but a C daemon); the crate `rppal` (also software timing, and a
  second way to reach the GPIO); a Rust copy of `pigpiod` with DMA (none exists, and a lot of unsafe code).
- **Result:** on a Pi 1-4 a frame can be a little less exact than with DMA when the Pi is very busy and the process has no real-time
  priority. Not tested on hardware yet: test a Pi 1-4 with real shutters before a release is used there; with problems, set
  `SOMFY_GPIO=pigpio`. Installations of the Python version need no `pigpiod` any more.

## ADR-16: Kubernetes through a Helm chart, released with the app

Status: accepted; the chart version `<version>.0` is replaced by ADR-30

- **Why:** asked for by the maintainer: run it on Kubernetes with Helm. The plain manifest in `deploy/kubernetes` had to be copied
  and edited for every registry, node and config.
- **Choice:** the chart `charts/somfy2mqtt`, in place of `deploy/kubernetes`. Its values have a schema
  (`values.schema.json`) that refuses unknown values. It is always one pod, replaced with `Recreate`. The config volume cannot be
  turned off, and `helm uninstall` keeps it (`helm.sh/resource-policy: keep`): it holds the rolling codes. `operateShutters.conf`
  with the MQTT password comes from a Secret, as the seed of an empty config volume (`SOMFY_CONFIG_SEED`), so the volume, not
  the Secret, keeps the rolling codes. Every release packages the chart as `<version>.0` (Helm needs three numbers), for the
  image of that release in `IMAGE_REPOSITORY`. It goes in the GitHub release, and to `oci://CHART_REPOSITORY` (default: the
  folder of `IMAGE_REPOSITORY` with `/charts`). `helm` is pinned in `tools.txt`.
- **Other options:** keep the plain manifest (no values, no schema); Kustomize (no package to release, and the same copy and
  edit per installation); the Secret as the config file itself (the rolling codes would be written to a read-only Secret, or be
  lost on every change of it).
- **Result:** `tests/chart.sh` checks what the chart renders, without Kubernetes; a real cluster is not tested. For
  `kubectl apply` without Helm, `helm template` makes the manifests.

## ADR-17: Secrets and certificates from OpenBao, through the External Secrets Operator

Status: accepted

- **Why:** asked for by the maintainer: on Kubernetes the secrets (`operateShutters.conf` with the MQTT password, the headers of
  the OTLP collector) and the certificates come from OpenBao, not from Secrets made by hand.
- **Choice:** the chart makes, with `openbao.enabled`, a `SecretStore` of the External Secrets Operator (`external-secrets.io/v1`,
  its Vault provider: OpenBao has the same API) with the Kubernetes auth of OpenBao for a ServiceAccount of the release, and
  `ExternalSecret`s that fill one Secret (config, OTLP headers, CA certificates) and one `kubernetes.io/tls` Secret for the
  Ingress. The pod uses them as it uses Secrets of your own: the config only as the seed of an empty volume (ADR-16), the CA
  certificates in `SSL_CERT_DIR`, next to the ones of the image in `SSL_CERT_FILE` (rustls reads both). A `SecretStore` or
  `ClusterSecretStore` that is already there can be used instead. The operator and OpenBao are not part of the chart.
- **Other options:** the OpenBao Agent Injector (a sidecar per pod, files only, and annotations that differ per version);
  the Secrets Store CSI driver (a volume only, no env, and a driver on every node); the app reading OpenBao itself (a token in
  the pod, and code for one kind of store).
- **Result:** a new value in OpenBao reaches the pod at its next start. `tests/chart.sh` checks what the chart renders; the
  operator and OpenBao are not tested. That `SSL_CERT_DIR` is trusted was tried by hand, with a private CA in front of an HTTPS
  server: without it, `UnknownIssuer`.

## ADR-18: A NetworkPolicy by default

Status: accepted

- **Why:** asked for by the maintainer. The web UI and the REST API have no login, and the pod has the MQTT password.
- **Choice:** the chart has a NetworkPolicy, on by default: in, only the HTTP port (from everywhere, or from `ingressFrom`); out,
  only DNS to CoreDNS, the MQTT ports, the port of the OTLP endpoint and of a pigpiod, to anywhere or to `egressTo`. More rules
  and ports can be added, and it can be turned off.
- **Other options:** none by default (open to everything, as before); deny all and let every installation add what it needs (it
  would not start with the defaults).
- **Result:** a pod with the network of the host (Echo) is not covered: Kubernetes does not apply a NetworkPolicy to it. A
  `GPIOHost` in the config needs `extraEgressPorts`. The policy needs a network plugin that enforces it; k3s has one.

## ADR-19: No Amazon Echo in somfy2mqtt: Home Assistant does it

Status: accepted

- **Why:** asked for by the maintainer: not needed. Home Assistant finds the shutters through MQTT discovery, and its Alexa
  integration gives them to Echo. The WeMo emulation (`src/alexa.rs`, from fauxmo) needed the network of the host, multicast
  and a port per shutter, which a container, Kubernetes and a NetworkPolicy (ADR-18) do not like.
- **Choice:** the Alexa module is gone, and with it the `echo` option of the chart and `-e` in `start.sh`. `-echo` / `-e` is
  still accepted, so the command lines and services of the Python version keep starting (ADR-1), but it does nothing and says
  so. A one-shot command with only `-echo` no longer waits. The REST API keeps `nameChanged`; only the web UI no longer explains
  the renaming of an Echo device.
- **Other options:** keep it (more code and the network of the host, for what Home Assistant already does); drop `-echo` as
  well (installations that start with `-e` would stop starting).
- **Result:** this replaces the part of ADR-1 about Amazon Echo; the fauxmo notice of ADR-10 and the Echo of ADR-18 no longer
  apply. Who used Echo directly needs Home Assistant with MQTT (`-mqtt`) and its Alexa integration.

## ADR-20: The image is Alpine, static, distroless and nonroot, for every Raspberry Pi 2 to 5

Status: accepted; the tags per architecture are replaced by ADR-23

- **Why:** asked for by the maintainer: Alpine images, distroless and nonroot like the Docker Hardened Images, that run on a
  Raspberry Pi 2, 3, 4 and 5. The image was Debian, ran as root, and had no arm/v7: a Pi 2, or any Pi with the 32-bit Raspberry
  Pi OS, could not run it.
- **Choice:** the build stage is `rust:alpine` and the root filesystem `alpine` (`BASE_RUST`, `BASE_ALPINE`), both on the
  platform of the build machine: the binary is static (musl) and cross-compiled for the image (`scripts/image-build.sh`),
  linked by `rust-lld`, with clang and an Alpine sysroot of that platform for C (the `otel-tls` feature). The final stage is
  `FROM scratch`: the binary, CA certificates, time zones and the users root and nonroot; it runs as `65532:65532`, the user
  of the Docker Hardened Images. Images for `linux/amd64`, `linux/arm64` and `linux/arm/v7` (Pi 2 and newer, 32-bit OS), each
  `<version>-<arch>`, and `<version>` for all three. somfy2mqtt no longer needs root: the local GPIO needs access to
  `/dev/gpiochip*`, which the group of the device gives; it stops at the start when it cannot write its config, and sends no
  frame whose rolling code it could not save. In compose and the chart: privileged for the devices of the host, the group of
  the devices, a read-only root filesystem, and port 80 through `net.ipv4.ip_unprivileged_port_start`.
- **Other options:** the Docker Hardened Images (no `linux/arm/v7`: no Pi 2, no 32-bit OS); Debian as before (larger, glibc,
  root); building each platform on that platform (`rust:alpine` has no arm/v7, and emulation is slow); a device plugin
  instead of privileged (one more component on every node).
- **Result:** the image is about 9 MB instead of 15 MB. Without root there is no real-time priority while sending (ADR-15): a
  frame can be a little less exact on a busy Pi; run it as `0:0`, or use `SOMFY_GPIO=pigpio`, when that is a problem. A folder
  of an older installation belongs to root: `chown -R 65532:65532` it once, or somfy2mqtt does not start. The arm/v7 image is
  tested with QEMU (`BINFMT`), not on a real Pi. This replaces the Debian base, the platforms and root of ADR-3; somfy2mqtt
  without root is a change from the Python version (ADR-1), which needed `sudo`.

## ADR-21: The images are published on a GitHub release, from its tag

Status: accepted; the build per architecture and its tags are replaced by ADR-23, "only with IMAGE_REPOSITORY" by ADR-24, the build from the tag by ADR-25

- **Why:** asked for by the maintainer: on a release, build and publish the container images. They were pushed by the build of
  a merge, before the release existed, and only that build could publish them.
- **Choice:** a workflow of its own, `publish.yml`, builds the images for amd64, arm64 and arm/v7 from the tag of the release,
  tests each with `tests/container.sh`, pushes `<version>-<arch>`, then `<version>` for all three. It runs on a published
  GitHub release, and by hand with a version. A release that GitHub Actions makes with `github.token` starts no workflow, so
  the build of a merge calls `publish.yml` itself, after its job `release`. Still only with `IMAGE_REPOSITORY`. The rest of
  ADR-13 stays: a release for every merge, after all builds and tests.
- **Other options:** keep the push in the build of the merge (no images for a release made by hand, nor again for an older
  one); make the release with a token of a person or an app, so that `on: release` runs (a secret to keep, for what one job
  call does); publish the images that the build tested, instead of building them again (an artifact of three images between
  workflows, and nothing to publish for a release made by hand).
- **Result:** the images come some minutes after the GitHub release, and a release can exist without its images when their
  build fails; run `publish` by hand to try again. The image of a merge is built twice: tested before the release, then
  built, tested and published from the tag. The chart of the release still points at `IMAGE_REPOSITORY:<version>`.

## ADR-22: A script puts the rulesets on GitHub

Status: accepted

- **Why:** asked for by the maintainer: the rulesets of `.github/rulesets` (ADR-12) only work once they are on GitHub, and an
  import by hand after every change is forgotten.
- **Choice:** `scripts/rulesets.sh` (`task rulesets:apply`) updates the ruleset of the same name through the API of GitHub, or
  creates it, with `gh` and the login of an admin. Rulesets on GitHub without a file here are left alone. Somebody runs it;
  it is not a workflow.
- **Other options:** a workflow (it needs a token with admin rights on the repository as a secret: whoever can change the
  workflow could turn off the protection); Terraform or Probot settings (one more tool or app for two files); the import by
  hand, as before.
- **Result:** after a change to a ruleset, run `task rulesets:apply` once it is merged. `tests/unit.sh` checks the calls with a
  fake `gh`, not GitHub itself.

## ADR-23: One multi-arch image per release, with an SBOM, provenance and a signed VEX

Status: accepted; the build and test in the publish workflow are replaced by ADR-25

- **Why:** asked for by the maintainer: one multi-arch build and image, and an SBOM and VEX with the published image, as the
  Docker Hardened Images have. A release had an image per architecture, `<version>-<arch>`, joined into `<version>` after
  the push, and nothing that says what is in it.
- **Choice:** `scripts/image.sh release` builds amd64, arm64 and arm/v7 in one `docker buildx build`, with a BuildKit of the
  pinned version (`BUILDKIT`): the stages run on the build machine (ADR-20), so one runner builds all three. It adds an SBOM
  per platform (SPDX, by the pinned Syft of BuildKit, `SBOM_SCANNER`) and provenance (SLSA, `mode=min`: no build arguments),
  as attestations in the image index, and pushes it by digest only. The publish workflow pulls each platform of exactly that
  digest and runs `tests/container.sh` on it; only then `crane tag` gives it `<version>`, the one tag of a release. The
  binary is built with `cargo auditable` (pinned by checksum), so the SBOM lists the crates that are in it. The SBOM lists
  only what is in the image: the stage `rootfs` installs `ca-certificates-bundle` and `tzdata` (no dependencies, no
  scripts) with `apk --root` for the platform of the image, and keeps their database `/lib/apk/db/installed` and
  `/etc/os-release`, so that Syft, and a scanner such as Trivy, find these two packages and nothing else. No stage is scanned
  apart. `vex.json` (OpenVEX) has the
  statements of the maintainers; `scripts/image.sh vex` makes the image the product of each and attaches it with
  `cosign attest --type openvex`, signed keyless with the identity of the workflow (GitHub OIDC, Sigstore).
- **Other options:** keep a build per architecture and join them (three images that are tested apart from what is tagged);
  keep the tags `<version>-<arch>` as well (Docker, containerd and Kubernetes choose the platform themselves); Syft on
  `Cargo.lock` (it lists crates of every platform and feature, also those not in the binary); the VEX unsigned, with `oras
  attach` (anybody with push rights could change it), or signed without the public log (verifiers have to accept that);
  `docker scout attestation add` (one more tool and login); scanning the stage `rootfs` (it lists all 18 packages of that
  Alpine, of the build machine, though only two are in the image); no package database in the image (an SBOM without the
  CA certificates and time zones).
- **Result:** a release has one tag; a platform is still reachable by its digest. The signature of the VEX is in the public
  log of Sigstore (Rekor), with the name of the image and of the workflow, also for a private repository. While `vex.json`
  has no statements there is no VEX: OpenVEX needs at least one. The image has `/lib` now, with only the package database:
  no libc and no loader (`tests/container-structure-test.yaml`). The own CAs of `certs/ca` are added to the bundle, so the
  file differs from the package. An own CA is also trusted by the BuildKit of a release for the registry and the mirror of
  docker.io. That the SBOM of each platform lists its 127 or 128 crates and exactly the two Alpine packages, of that
  platform, was checked by hand with a build into an OCI archive; the push, the tag and the signature only run in GitHub
  Actions.

## ADR-24: In GitHub Actions a release goes to ghcr.io of the repository by default

Status: accepted

- **Why:** reported by the maintainer: the releases were not published as a container. Without `IMAGE_REPOSITORY` in the
  variable `ENV_FILE`, the publish workflow built and tested the image, then published nothing and still passed; the Helm
  chart was only in the GitHub release.
- **Choice:** in GitHub Actions (`GITHUB_ACTIONS=true`), an empty `IMAGE_REPOSITORY` means `ghcr.io/<owner>/<repository>`,
  in lower case (`scripts/lib.sh`), so the image goes there and the chart to `ghcr.io/<owner>/charts`, with
  `github.token` (`packages: write`). An `IMAGE_REPOSITORY` in `ENV_FILE` still wins. The image has the label and the index
  annotation `org.opencontainers.image.source` with the URL of the repository, which links the package of ghcr.io to it.
  A step that publishes nothing says so with a warning.
- **Other options:** keep the variable required (the reported problem); a default in every workflow step (the same rule in
  many places); a default outside GitHub Actions too (a local `task image:release` would push without being asked).
- **Result:** the first release makes the packages `somfy2mqtt` and `charts/somfy2mqtt` on ghcr.io. A new package can start
  as private: check its visibility under *Packages* once. Another registry needs `IMAGE_REPOSITORY` in `ENV_FILE`, and
  `REGISTRY_USERNAME` and `REGISTRY_PASSWORD`.

## ADR-25: Build the image once: a release promotes the image that was tested

Status: accepted

- **Why:** asked for by the maintainer: the release and the publish workflow built the image again from the tag, though the
  build of the merge had already built and tested it. A new build is other bytes than the tested ones, and costs a build and
  a test more.
- **Choice:** the build of a merge to `main` makes the image once (`image-build`): the multi-arch build of ADR-23, with
  SBOM and provenance, pushed to `IMAGE_REPOSITORY` by digest only. `image-test` pulls every platform of exactly that digest
  and runs `tests/container.sh`. After all tests the job `release` tags it `sha-<commit>` (`scripts/image.sh mark`): only a
  tested image has that tag. `publish` then promotes and builds nothing: the digest of the build, or that of `sha-<commit>`
  of the release's commit (`scripts/image.sh resolve`), gets the tag `<version>` and the VEX. A pull request still builds and
  tests each platform apart, and pushes nothing.
- **Other options:** build again from the tag (ADR-21, ADR-23: untested bytes); keep the tested image as an artifact of the
  workflow (three images of about 9 MB between workflows, and none for a release made by hand); push only on a release (the
  build of the merge has nothing to promote).
- **Result:** every merge pushes an image by digest, also one whose tests fail: it gets no tag. `sha-<commit>` tags stay in
  the registry, one per merge. A GitHub release made by hand can only be of a commit that the build of `main` built and
  tested; for another it fails with a message. The VEX is still attached at the promotion, from `vex.json` of the tag. The
  chart of the release still runs `IMAGE_REPOSITORY:<version>`.
  
## ADR-26: The log also goes to the console, at a level of the config

Status: accepted

- **Why:** asked for by the maintainer: in a container the log is what the process writes to stdout (`docker logs`,
  `kubectl logs`). The log was only in the file `<LogLocation>/operateShutters.log`, always at DEBUG.
- **Choice:** every log line goes to stdout as well, in the format of the file; the file stays (ADR-1: installations and
  tools read it). `LogConsole = False` in `[General]` turns the console off. `LogLevel` chooses the level, with the names of
  Python: DEBUG, INFO, WARNING or ERROR (also WARN and CRITICAL); DEBUG when absent, as before. The environment variable
  `SOMFY_LOG_LEVEL` wins over it, also for the lines before the config is read. Libraries still only log warnings and errors.
  The unformatted start-up messages stay on stderr.
- **Other options:** only the console in a container (two ways to run, and the file is gone for the tools); stderr for the
  log (stdout is what a log collector reads first, and stderr is for the start-up messages); a crate such as `env_logger`
  (another format than the file, and `RUST_LOG` instead of the config of the Python version).
- **Result:** the log is written twice; on a Pi with an SD card the console of a service goes to the journal. A bad
  `LogLevel` is logged and the default used. The level also applies to the OpenTelemetry log export.

## ADR-27: A changed config file reloads the service

Status: accepted

- **Why:** asked for by the maintainer: a change of `operateShutters.conf`, by hand, by a ConfigMap or a Secret of
  Kubernetes, took a restart by hand.
- **Choice:** a running service (`-a`, `-d`, `-mqtt`) looks at the file every 5 seconds. A change that the process did not
  make itself reloads it when the file stayed the same for one more look and loads without an error: the service stops
  gracefully (the moves settle, every rolling code is saved) and starts again in the same process with the same arguments
  (`exec`: in a container it stays PID 1, the container does not restart). SIGHUP does the same. The process knows the
  content that it last read or wrote, so its own writes, such as the rolling code before every frame, never reload it. A
  change that does not load is logged once and not used: the running service goes on.
- **Other options:** a reload of each part in place (every part keeps the settings of the start: much code, and half-applied
  settings); inotify (not for every file system and volume of Kubernetes, and another dependency); the modification time
  (our own writes change it too); exit and let Docker or Kubernetes restart it (a restart count, a back-off, and nothing
  restarts it without a supervisor).
- **Result:** a change takes 5 to 10 seconds, and a reload some seconds of no web UI and no MQTT. A change by someone else
  that our own write took in (both at once) still reloads, from the merged file. One-shot commands do not watch the file.

## ADR-28: The MQTT discovery follows the current rules of Home Assistant

Status: accepted

- **Why:** asked for by the maintainer: check the MQTT messages against the current Home Assistant (the documentation of
  2026.12). The discovery of the Python version used `object_id`, which Home Assistant no longer reads; named the cover so
  that its friendly name was the device name twice ("Somfy Living Room Living Room"); had no `origin`; and did not answer
  the birth message `homeassistant/status`, so after a restart of Home Assistant the states could be missing.
- **Choice:** the topics and the command and state payloads stay the same (ADR-1). In the discovery: `default_entity_id`
  (`cover.<name>`, `binary_sensor.<bridge>_connectivity`) instead of `object_id`; the cover is the main feature of its
  device (`name: null`); `availability` is a list, as documented; an `origin` with the name, version and URL of somfy2mqtt;
  the connectivity sensor has no `availability` on its own state topic, so it shows the bridge offline instead of
  unavailable. With discovery on, the bridge subscribes to `homeassistant/status` and on `online` publishes the discovery,
  the availability and the states again.
- **Other options:** keep the payloads of the Python version (an entity ID that Home Assistant ignores, and a doubled
  name); device discovery (`homeassistant/device/<id>/config`), which Home Assistant recommends for a device with several
  entities, and each device here has one; a random delay before the answer to the birth message (one bridge, and the
  network loop must not wait).
- **Result:** entities that Home Assistant already has keep their entity ID and their own names (the `unique_id` stays);
  only a name that was not changed in Home Assistant becomes "Somfy Living Room". New entities get the entity ID of
  `default_entity_id`. The Home Assistant component, which uses the REST API, does not change.

## ADR-29: Quick merges share one release

Status: accepted

- **Why:** found when the merges were checked: #9 and #8 were merged within minutes, and the run of #8 was cancelled, so it
  got no release of its own. GitHub keeps one running and one waiting run per concurrency group: a newer run that waits
  cancels the run that waited before it.
- **Choice:** that is how it works. A run of `main` is never cancelled while it runs (`cancel-in-progress` only for pull
  requests), and the newest waiting run always runs, so the last merge of a burst gets a release. That release tags its
  commit, which holds every merge before it, and its notes (`--generate-notes`) list every pull request since the previous
  release. A merge whose run was cancelled is in the next release.
- **Other options:** a release for every merge: a queue that GitHub concurrency does not offer, so a job that releases each
  untagged merge in order, or a merge queue (more to keep working, and the releases of one burst would differ only by some
  commits); `cancel-in-progress` for `main` too (a release could stop halfway, after the tag).
- **Result:** not every merge has its own version: the version of a merge is that of the first release that holds it. A
  cancelled run shows as cancelled on its commit; that is no failure. The check `checks` of that run is cancelled too, which
  is fine: `main` only takes reviewed pull requests that passed their checks.

## ADR-30: The version is yyyy.m.index, a SemVer version

Status: accepted

- **Why:** asked for by the maintainer: `yyyymm.index` (ADR-14) is no SemVer version, which Cargo and Helm need. The chart
  had to be `<version>.0`, and `Cargo.toml` could not have the version of a release.
- **Choice:** `scripts/version.sh` gives `yyyy.m.index`: `2026.12.0`, then `2026.12.1`, and `2027.1.0` in January. The month
  has no leading zero, because SemVer allows none (`2027.01.0` is refused by Cargo and Helm); the index starts at 0 in every
  month (UTC). The same version is the tag, the GitHub release, the container tag and the chart version, also its
  `appVersion`. The ruleset protects the tags `yyyy.*` and still the old `yyyymm.*`. The rest of ADR-13 and ADR-14 stays.
- **Other options:** a leading zero, `yyyy.mm.index` (no SemVer, so not for Cargo or Helm); keep `yyyymm.index` with `.0`
  for the chart (two versions for one release); `yyyy.mm.dd-index` or a date in the build metadata (`+...` is ignored when
  versions are compared).
- **Result:** the versions of `yyyymm.index` do not count for the next index. Compared as SemVer, an old version such as
  `202612.4` is higher than every new one (major 202612 against 2026): `--latest` of the GitHub release names the newest
  one, but a tool that takes the highest SemVer, such as `helm install` without `--version`, picks the old chart until the
  old releases are deleted. The crate gets the version of the release by ADR-31.

## ADR-31: The crate has the version of its release

Status: accepted

- **Why:** asked for by the maintainer: `Cargo.toml` said `0.1.0`, so the binaries and the image told OpenTelemetry
  (`service.version`) and Home Assistant (`origin.sw_version`) a version that no release had.
- **Choice:** in Git the version of the crate is the placeholder `0.0.0`, like the chart (ADR-16). For a merge, the jobs
  `binaries` and `image-build` run `scripts/cargo-version.sh <version>` before the build: it puts the version of the release
  (ADR-30), which the job `plan` chose, into `Cargo.toml` and `Cargo.lock`, so `--locked` still holds. The log says the
  version at the start.
- **Other options:** commit the version to `Cargo.toml` with every release (a commit by GitHub Actions on the protected
  `main` after every merge); an environment variable read by `option_env!` (a second version next to that of Cargo);
  `cargo set-version` of cargo-edit (another tool to pin, for two lines).
- **Result:** a build of a pull request or by hand says `0.0.0`: it is no release. The binaries of a merge are built before
  its tag exists, with the version that the tag then gets; the runs of `main` do not overlap (one concurrency group), so two
  releases cannot be built with one version.


