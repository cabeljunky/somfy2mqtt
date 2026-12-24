# Use cases

What this repository is for. Every use case has the requirement, how to use it, and the tests that show it works. Start here for
every change: something new is a new use case with a test. [Decisions](decisions.md) has the reasons behind the design.

`task test:unit` checks that every use case names a test and that this test exists. The text between quotes is in that file:
a Rust test (`fn <name>`, run by `task test:rust`) or a line of a test script.

## UC-1: Move my shutters from the web UI, the REST API and the command line

I can open, close, stop and set a position of every shutter, and add, change and remove shutters, from a browser, from other
programs and from a shell.

How: [Using it](using.md). Design: ADR-1, ADR-2.

- `src/webserver.rs`: "fn shutter_commands"
- `src/webserver.rs`: "fn add_edit_delete_shutter"
- `src/webserver.rs`: "fn password_checks"
- `src/main.rs`: "fn parses_python_style_options"
- `src/shutter.rs`: "fn partial_moves_stop_at_requested_position"
- `src/shutter.rs`: "fn stop_mid_travel_estimates_position"

Not tested: a real shutter. The position is a model from the travel times; a shutter that someone moves by hand is not seen.

## UC-2: Use my shutters in Home Assistant

Home Assistant finds every shutter by MQTT discovery, moves it, and sees its position. The discovery follows the rules of
the current Home Assistant, and after a restart of Home Assistant it has the shutters and their states again.

How: `-mqtt`, and `[MQTT]` in `operateShutters.conf`. Design: ADR-1, ADR-28.

- `src/mqtt.rs`: "fn discovery_payloads"
- `src/mqtt.rs`: "fn discovery_follows_home_assistant"
- `src/mqtt.rs`: "fn home_assistant_birth_announces_again"
- `src/mqtt.rs`: "fn position_states"

Not tested: a real broker and Home Assistant. The tests check the messages, not the connection.

## UC-3: A command line of the Python version with `-echo` still starts

somfy2mqtt has no Amazon Echo (ADR-19): voice control is Home Assistant's job (UC-2). An installation that starts with `-echo`
or `-e` keeps starting; the option does nothing and says so.

How: [Using it](using.md). Design: ADR-19, ADR-1.

- `src/main.rs`: "fn echo_is_accepted_and_ignored"
- `tests/chart.sh`: "the chart has no Amazon Echo any more"

## UC-4: Move the shutters on a schedule, also at sunrise and sunset

Shutters move at a time, or at sunrise or sunset with a delay, on the days that I choose.

How: `-auto`, and the schedule in the web UI. Design: ADR-1.

- `src/scheduler.rs`: "fn dispatches_due_actions"
- `src/scheduler.rs`: "fn plans_events_due_later_today_grouped_by_time"
- `src/scheduler.rs`: "fn invalid_schedule_is_not_persisted"
- `src/sun.rs`: "fn greenwich_equinox_and_solstice"
- `src/sun.rs`: "fn polar_night_has_no_sunrise"

## UC-5: My physical remotes keep working, and the position follows them

When I press a Somfy remote, the shutters that it controls move, and somfy2mqtt and Home Assistant know their new position.

How: `RXGPIO` and a 433.42 MHz receiver. Design: ADR-2.

- `src/receiver.rs`: "fn known_remote_moves_mapped_shutters_once_per_press"
- `src/receiver.rs`: "fn unknown_remote_is_remembered_and_own_address_dropped"
- `src/rts.rs`: "fn clock_skew_and_jitter"
- `src/rts.rs`: "fn corrupted_bit_rejected_by_checksum"
- `src/shutter.rs`: "fn external_command_updates_position_without_transmitting"

Not tested: a real receiver. The tests decode recorded and made-up edges.

## UC-6: Switch from the Python version without pairing the shutters again

I replace `operateShutters.py` by somfy2mqtt and keep `operateShutters.conf`: the shutters, the rolling codes, the schedule and the
settings.

How: [README](../README.md#differences-from-the-python-version). Design: ADR-1.

- `src/rts.rs`: "fn matches_known_vectors"
- `src/config.rs`: "fn shipped_default_config_loads"
- `src/config.rs`: "fn write_and_remove_keep_comments_and_survive_reload"
- `src/ini.rs`: "fn parses_like_raw_config_parser"
- `src/shutter.rs`: "fn rolling_code_increases_with_every_command"
- `src/shutter.rs`: "fn failed_prepare_keeps_rolling_code_and_releases_lock"
- `src/rf/cc1101.rs`: "fn register_values_match_python_cc1101"

Not tested: the frames on the air. The tests compare them with frames of the Python version.

## UC-7: It runs on every Raspberry Pi, and on another machine with the GPIO of a Pi

somfy2mqtt sends on a Raspberry Pi 1 to 5 by itself, in Rust, without `pigpiod`; through `pigpiod` or `rgpiod` on another Pi; or
without GPIO for development.

How: [README](../README.md#gpio). Design: ADR-2, ADR-15.

- `src/gpio/mod.rs`: "fn every_local_pi_uses_the_rust_character_device"
- `src/gpio/mod.rs`: "fn pigpiod_only_when_asked_for"
- `src/gpio/pi_model.rs`: "fn finds_the_header_chip_of_every_pi"
- `tests/container-structure-test.yaml`: "no pigpio daemon: the GPIO is driven in Rust"
- `src/gpio/mod.rs`: "fn gpio_host_selects_remote_backend"
- `src/gpio/mod.rs`: "fn none_runs_without_gpio"
- `src/gpio/pigpio.rs`: "fn command_encoding"
- `src/gpio/pi_model.rs`: "fn model_and_revision_detection"
- `src/rf/mod.rs`: "fn txgpio_is_validated"

Not tested: the hardware, and the timing of the waveform on a Pi 1-4. GitHub Actions has no Raspberry Pi; the tests use fakes of
`pigpiod` and of the radio.

## UC-8: Run it in a container or on Kubernetes, restarted only when it hangs

A small image without a shell starts, says when it is started, live and ready, and stops cleanly. A broker that is down makes it
not ready, but does not restart it.

How: [Running it](running.md). Design: ADR-3, ADR-4, ADR-16.

- `src/health.rs`: "fn startup_then_ready"
- `src/health.rs`: "fn missing_heartbeat_fails_liveness"
- `src/webserver.rs`: "fn probes_report_503_until_ready"
- `src/main.rs`: "fn healthcheck_exit_codes"
- `tests/container.sh`: "without a broker it is not ready"
- `tests/container.sh`: "a graceful stop"
- `tests/chart.sh`: "the probes of the image"

Not tested: Kubernetes itself. The chart uses the same probes as the container test.

## UC-9: See what it does in my monitoring

Metrics, traces and logs go to an OpenTelemetry Collector, when I turn it on.

How: [Running it](running.md#opentelemetry). Design: ADR-5.

- `src/telemetry.rs`: "fn disabled_by_default"
- `src/telemetry.rs`: "fn environment_overrides_and_enables"
- `src/telemetry.rs`: "fn exports_all_signals_over_otlp_http"
- `src/telemetry.rs`: "fn gauges_observe_shutters_and_health"
- `src/config.rs`: "fn opentelemetry_section"

Not tested: `https://` endpoints (feature `otel-tls`) against a real collector.

## UC-10: Build the Raspberry Pi binaries with only Docker on my computer

`task build` makes the binaries for both Raspberry Pi OS variants in the devcontainer, on a Mac or on Linux, without other tools.

How: [Building it](building.md). Design: ADR-7, ADR-9.

- `tests/unit.sh`: "task build makes the binaries of both Raspberry Pi OS variants"
- `tests/unit.sh`: "task build runs in the devcontainer service of .devcontainer/compose.yaml"
- `tests/unit.sh`: "the devcontainer gets the settings of the .env of the repository"
- `tests/unit.sh`: "an editor gets the .env of the repository too"
- `tests/unit.sh`: "the compose.yaml of the app has no devcontainer"
- `tests/unit.sh`: "on Linux the files keep the owner of the caller"
- `tests/unit.sh`: "the devcontainer builds in target/linux, apart from the builds of the computer"
- `tests/unit.sh`: "the features of .env are built"
- `tests/unit.sh`: "task build makes binaries for the CPU of a Raspberry Pi 2, 3, 4 and 5, for the OS variants they have"
- `tests/unit.sh`: "the binary of a Raspberry Pi 2 is built for its Cortex-A7, 32-bit"
- `tests/binaries.sh`: "every binary starts on a model of the CPU of its Raspberry Pi"
- `tests/binaries.sh`: "a binary for every Raspberry Pi 2, 3, 4 and 5"
- `tests/unit.sh`: "the build makes every binary of task build, each in a job of its own"
- `tests/unit.sh`: "the binary of a Raspberry Pi 5 is built for its Cortex-A76"

Not tested here: the image of the devcontainer. GitHub Actions builds the binaries in it on every pull request, one job per binary, and starts each
one on a QEMU model of the CPU of its Pi (`tests/binaries.sh`); not on a real Pi. QEMU has no 32-bit model of the Cortex-A53, A72
or A76: the `rpi3/4/5-armv7` ones start on its ARMv8 model `max`.

## UC-11: Get everything through my own registry

The base images, the Debian packages, the crates, Rust and the tools, in the container build, the devcontainer and GitHub
Actions, can come from my own artifact registry; and the container runs from my registry, also on Kubernetes.

How: `REGISTRY_*`, `ALPINE_MIRROR`, `DEBIAN_MIRROR`, `CARGO_REGISTRY_MIRROR`, `RUSTUP_DIST_SERVER`, `PIP_INDEX_URL`, `HELM_MIRROR`,
`GITHUB_MIRROR`, `IMAGE_REPOSITORY` and `CHART_REPOSITORY` in `.env`; own CAs in `certs/ca`; `image.registry` of the chart.
Design: ADR-6, ADR-16.

- `tests/unit.sh`: "the base images come from the mirror of .env"
- `tests/unit.sh`: "the packages in the image build come from the mirrors of .env"
- `tests/unit.sh`: "compose.yaml runs the image of your registry"
- `tests/chart.sh`: "the image comes from your registry"
- `tests/chart.sh`: "a private registry with a pull secret"
- `tests/chart.sh`: "a release package points at its image"
- `tests/chart.sh`: "the chart goes next to the image, in /charts"
- `tests/unit.sh`: "the devcontainer uses the registry of .env"

Not tested here: a real mirror. A build with a mirror that does not exist fails at that mirror (tried by hand).

## UC-12: Keep every version pinned, and get a suggestion when there is a newer one

A build gives the same result tomorrow, and a pull request tells me about a newer Rust, base image or tool.

How: [Versions](versions.md). Design: ADR-8.

- `tests/unit.sh`: "the image is built from the pinned base images"
- `tests/unit.sh`: "versions.sh update rust writes rust-toolchain.toml"
- `tests/unit.sh`: "versions.sh update alpine pins the image by digest"
- `tests/unit.sh`: "the pins agree after an update"
- `tests/unit.sh`: "a Containerfile with other versions"
- `tests/unit.sh`: "an image with another Rust than rust-toolchain.toml"

Not tested here: the pull request that the `versions` workflow opens.

## UC-13: No secrets leave my installation

`operateShutters.conf` (rolling codes, MQTT password, GPS position) and log files are never in Git or in a build context.

How: `task validate -- secrets`. Design: ADR-3, ADR-10.

- `tests/unit.sh`: "the configuration of an installation is never committed"
- `tests/unit.sh`: "the build context is an allowlist, without operateShutters.conf"
- `tests/unit.sh`: "load_env reads values and does not run them"

## UC-14: See how it fits together

I can see the parts, their connections and how they are used in diagrams that agree with the use cases and decisions.

How: [Architecture](architecture.md). Design: ADR-11.

- `tests/unit.sh`: "the architecture is valid and its pages are up to date"

Not tested: that the model agrees with the code. Who changes the code has to change the model.

## UC-15: Only reviewed and tested changes reach main

Every change to `main` went through a pull request with a review and all tests, and has a name that says what it is.

How: [Rules of main](../CONTRIBUTING.md#rules-of-main) and [Names](../CONTRIBUTING.md#names); `task rulesets:apply` puts the
rulesets on GitHub. Design: ADR-12, ADR-22.

- `tests/unit.sh`: "the ruleset of main requires the checks of every pull request"
- `tests/unit.sh`: "the job checks waits for every other job of the build"
- `tests/unit.sh`: "names: $want for $branch, $title"
- `tests/unit.sh`: "rulesets.sh updates the ruleset of main, by its id"
- `tests/unit.sh`: "rulesets.sh creates the ruleset of the release tags"
- `tests/unit.sh`: "rulesets.sh leaves a ruleset without a file alone"
- `tests/unit.sh`: "rulesets.sh for the repository that is given"

Not tested: the rulesets on GitHub itself, and the API of GitHub: `gh` is a fake. Somebody runs `task rulesets:apply` after
every change.

## UC-16: Get a release of every merge

After a merge to `main` I can download the tested binaries, with a version that says from which month it is: from its own
release or, after quick merges, from the next one, which holds it (ADR-29). And every published GitHub release, also one made by hand, gets the one multi-arch container image for amd64, arm64 and arm/v7
that the build of its commit made and tested: exactly those bytes, promoted to the tag of the version, never built again. On
ghcr.io of the repository, or in the `IMAGE_REPOSITORY` of `ENV_FILE`. The Helm chart goes next to it.

How: nothing to do: [Release](versions.md#release). Design: ADR-13, ADR-14, ADR-21, ADR-23, ADR-24, ADR-25, ADR-30, ADR-31.

- `tests/unit.sh`: "the next release is one higher, also after 9, and the old form yyyymm.index does not count"
- `tests/unit.sh`: "the first release of a month has index 0, other tags do not count"
- `tests/unit.sh`: "after the release with index 0 comes 1"
- `tests/unit.sh`: "a month with a leading zero, which is no SemVer"
- `tests/unit.sh`: "the version of this month is a SemVer version, for Cargo and Helm"
- `tests/unit.sh`: "a version yyyymm.index, the old form"
- `tests/unit.sh`: "the crate in Git has the placeholder version 0.0.0, no release"
- `tests/unit.sh`: "a release gives the crate its version, in Cargo.toml and Cargo.lock"
- `tests/unit.sh`: "only the version of the crate changes, not that of a dependency"
- `tests/unit.sh`: "the crate gets no version that is no release version"
- `tests/unit.sh`: "a merge builds the binaries and the image with the version of its release"
- `tests/container.sh`: "the log says the version of the binary"
- `tests/unit.sh`: "one multi-arch image for every Raspberry Pi 2 to 5 and PCs: amd64, arm64 and arm/v7"
- `tests/unit.sh`: "a release is pushed by its digest only, without a tag"
- `tests/unit.sh`: "a release gives the digest of the image"
- `tests/unit.sh`: "the test of a release pulls one platform of exactly that image"
- `tests/unit.sh`: "and tests it as somfy2mqtt:dev"
- `tests/unit.sh`: "the tested image gets the version as its one tag"
- `tests/unit.sh`: "a tested image gets the tag of its commit"
- `tests/unit.sh`: "a mark without a full commit"
- `tests/unit.sh`: "a release finds the tested image of its commit"
- `tests/unit.sh`: "by the tag of the commit"
- `tests/unit.sh`: "no release of a commit that main did not build and test"
- `tests/unit.sh`: "a tag without a release version"
- `tests/unit.sh`: "a tag without a digest"
- `tests/unit.sh`: "in GitHub Actions a release goes to ghcr.io of the repository"
- `tests/unit.sh`: "an IMAGE_REPOSITORY of .env wins"
- `tests/unit.sh`: "outside GitHub Actions no registry by itself"
- `tests/unit.sh`: "the image names the repository of its source, so ghcr.io links its package"
- `tests/unit.sh`: "only the build of a merge builds the image of a release"
- `tests/unit.sh`: "the image of a merge is built once, and only for a merge"
- `tests/unit.sh`: "every platform of exactly that image is tested, by its digest"
- `tests/unit.sh`: "only a release after all tests marks the image as tested"
- `tests/unit.sh`: "the release marks the tested image with its commit"
- `tests/unit.sh`: "a release promotes the tested image, and builds nothing"
- `tests/unit.sh`: "a published GitHub release publishes the images"
- `tests/unit.sh`: "the release of a merge publishes the images, after the release"
- `tests/unit.sh`: "the release of a merge promotes the digest that was tested"
- `tests/unit.sh`: "a running build of main is never cancelled, so the newest merge gets a release"
- `tests/unit.sh`: "a release lists every pull request since the previous one, at its commit"

Not tested: the steps in GitHub Actions that make the tag, the release and the push. They only run on `main` and on a release.

## UC-17: Install it on Kubernetes with Helm

`helm install` runs it on the Pi with the transmitter, with the image of my registry and my `operateShutters.conf` from a Secret.
An upgrade, a new config or `helm uninstall` never loses the rolling codes, and there is never a second pod on the radio.

How: [Running it](running.md#kubernetes). Design: ADR-16, ADR-4.

- `tests/chart.sh`: "the chart passes helm lint"
- `tests/chart.sh`: "every rendered file is valid YAML"
- `tests/chart.sh`: "one pod, and never two at once"
- `tests/chart.sh`: "helm uninstall keeps the rolling codes"
- `tests/chart.sh`: "the config of a Secret seeds an empty volume"
- `tests/chart.sh`: "the config volume cannot be turned off"
- `tests/chart.sh`: "the network of the host only when asked for"
- `tests/chart.sh`: "more options after the -a -m of the image"
- `tests/chart.sh`: "pigpiod only when asked for"
- `tests/chart.sh`: "the schema refuses an unknown value"
- `tests/chart.sh`: "the chart of a release has its version, also as appVersion"
- `src/main.rs`: "fn a_missing_config_is_created_from_the_seed"
- `tests/container-structure-test.yaml`: "seed of the configuration, for an empty volume (Kubernetes)"

Not tested: a real cluster, the storage classes of k3s and a pull from a private registry.

## UC-18: Take the secrets and certificates from OpenBao

On Kubernetes the config with the MQTT password, the headers of my OTLP collector, the CA certificates I trust and the
certificate of the Ingress come from my OpenBao, through the External Secrets Operator.

How: [Running it](running.md#secrets-and-certificates-from-openbao). Design: ADR-17, ADR-16.

- `tests/chart.sh`: "OpenBao: a SecretStore with the Kubernetes auth of the ServiceAccount"
- `tests/chart.sh`: "the pod runs as that ServiceAccount, without a token of the Kubernetes API"
- `tests/chart.sh`: "the config from OpenBao seeds an empty volume"
- `tests/chart.sh`: "OpenBao fills one Secret: the config, the OTLP headers and the CAs"
- `tests/chart.sh`: "the OTLP headers come from OpenBao"
- `tests/chart.sh`: "CA certificates from OpenBao are trusted besides those of the image"
- `tests/chart.sh`: "the certificate of the Ingress comes from OpenBao"
- `tests/chart.sh`: "a ClusterSecretStore of your own"
- `tests/chart.sh`: "CA certificates of a Secret of your own"
- `tests/chart.sh`: "the seed of the config comes one way"
- `tests/chart.sh`: "OpenBao without a key is refused"

Not tested: OpenBao and the External Secrets Operator themselves. That `SSL_CERT_DIR` is trusted was tried by hand (ADR-17).

## UC-19: Let the pod reach only what it needs

On Kubernetes the pod is only reached on its web port, and only reaches DNS, my MQTT broker, my OTLP collector and pigpiod.

How: [Running it](running.md#network-policy). Design: ADR-18.

- `tests/chart.sh`: "a default NetworkPolicy lets in only the web UI"
- `tests/chart.sh`: "the NetworkPolicy lets out DNS, MQTT, the OTLP collector and pigpiod"
- `tests/chart.sh`: "DNS only to CoreDNS"
- `tests/chart.sh`: "the port of an https collector without a port is 443"
- `tests/chart.sh`: "only the Ingress controller may open the web UI"
- `tests/chart.sh`: "more ports out, such as rgpiod of a GPIOHost"
- `tests/chart.sh`: "the NetworkPolicy can be turned off"

Not tested: a network plugin that enforces it, and the probes of the kubelet through it.

## UC-20: Run the container on any Raspberry Pi 2 to 5, as nonroot

The image runs on a Pi 2, 3, 4 and 5, with the 32-bit or the 64-bit Raspberry Pi OS, and on a PC. It has only a static binary,
and runs as nonroot, like the Docker Hardened Images. It never sends a rolling code that it could not save.

How: [Running it](running.md#containers-and-kubernetes). Design: ADR-20, ADR-3.

- `tests/unit.sh`: "one multi-arch image for every Raspberry Pi 2 to 5 and PCs: amd64, arm64 and arm/v7"
- `tests/unit.sh`: "the image of a Pi 2 is built for linux/arm/v7, also on another machine"
- `tests/container-structure-test.yaml`: "the users of the Docker Hardened Images: root and nonroot"
- `tests/container-structure-test.yaml`: "the config belongs to nonroot, and only nonroot reads it (the MQTT password)"
- `tests/container-structure-test.yaml`: "no libc or loader: the binary is static"
- `tests/container.sh`: "a graceful stop"
- `src/main.rs`: "fn a_config_that_cannot_be_written_stops_the_start"
- `src/shutter.rs`: "fn unsaved_rolling_code_is_not_sent"
- `src/gpio/mod.rs`: "fn a_gpiochip_without_access_says_how_to_get_it"
- `tests/chart.sh`: "the pod runs as nonroot, like the DHI images"
- `tests/chart.sh`: "port 80 without root: unprivileged ports in the pod"
- `tests/chart.sh`: "a read-only root filesystem, with /tmp and /run/lock in memory"
- `tests/chart.sh`: "the network of the host with port 80 needs root"

Not tested: a real Pi, and the GPIO as nonroot. GitHub Actions starts the arm/v7 image with QEMU; arm64 and amd64 natively.

## UC-21: Know what is in the image, and which vulnerabilities do not apply

The published image says what it is made of and how it was built, like the Docker Hardened Images: an SBOM and provenance for
every platform, and the VEX statements of the maintainers, signed, so that a scanner such as Trivy or Grype can leave out what
does not apply.

How: [Release](versions.md#sbom-provenance-and-vex); statements in `vex.json`. Design: ADR-23.

- `tests/unit.sh`: "a release has an SBOM, by the pinned Syft of BuildKit"
- `tests/unit.sh`: "a release has provenance"
- `tests/unit.sh`: "the binary has its crates in it, by the pinned cargo auditable"
- `tests/container-structure-test.yaml`: "the SBOM lists only what is in the image: ca-certificates-bundle and tzdata"
- `tests/container-structure-test.yaml`: "scanners know the packages are of Alpine"
- `tests/unit.sh`: "a release is built by the pinned BuildKit"
- `tests/unit.sh`: "no VEX while vex.json has no statements"
- `tests/unit.sh`: "the VEX is a signed OpenVEX attestation of the image, by its digest"
- `tests/unit.sh`: "of exactly the image of the release"
- `tests/unit.sh`: "the VEX names the image as the product of every statement"
- `tests/unit.sh`: "the VEX has only the fields of OpenVEX"
- `tests/unit.sh`: "the VEX is signed by the identity of the workflow"

Not tested here: BuildKit, Syft, cosign and Sigstore themselves; the tests use fakes. What the SBOM lists was checked by hand,
with a build into an OCI archive (ADR-23).

## UC-22: Read the log of the container, at the level you choose, and change the config without a restart

The log is on the console, as is the standard for a container (`docker logs`, `kubectl logs`), and still in the log file.
`LogLevel` in `[General]` (or `SOMFY_LOG_LEVEL`) makes it less: DEBUG, INFO, WARNING or ERROR. A change of
`operateShutters.conf` reloads the running service within some seconds; its own writes of the rolling codes never do.

How: `LogLevel = INFO`, `LogConsole = False` in [defaultConfig.conf](../defaultConfig.conf); edit the file, or `kill -HUP`.
Design: ADR-26, ADR-27.

- `src/logging.rs`: "fn log_lines_go_to_the_console_and_the_file"
- `src/logging.rs`: "fn log_level_drops_what_is_below_it"
- `src/logging.rs`: "fn log_levels_have_the_python_names"
- `src/logging.rs`: "fn without_the_console_no_console_lines"
- `src/config.rs`: "fn log_level_and_console_settings"
- `src/config.rs`: "fn own_writes_are_no_change_on_disk"
- `src/config.rs`: "fn a_change_by_someone_else_is_seen"
- `src/config.rs`: "fn a_change_by_someone_else_that_our_write_took_in_is_still_seen"
- `src/reload.rs`: "fn own_writes_never_reload"
- `src/reload.rs`: "fn a_change_that_stays_and_loads_reloads"
- `src/reload.rs`: "fn a_change_that_does_not_load_is_not_used"
- `tests/container.sh`: "the log goes to the console"
- `tests/container.sh`: "a reload starts it again in the same container"
- `tests/container.sh`: "after the reload it starts"

Not tested here: the reload by a change of the file in a running container (the image has no shell to edit it; the tests of
`src/reload.rs` cover the watcher, the container test the reload by SIGHUP); a ConfigMap or Secret of Kubernetes, whose
update can take a minute to reach the pod.

