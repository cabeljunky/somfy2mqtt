# somfy2mqtt

Control Somfy RTS shutters from a Raspberry Pi with a 433.42 MHz transmitter: from the web UI, MQTT / Home Assistant, Amazon
Echo (through Home Assistant), a schedule and the command line. A Rust port of [cabeljunky/somfy2mqtt](https://github.com/cabeljunky/somfy2mqtt)
(Pi-Somfy), and a drop-in replacement for `operateShutters.py`: the same options, the same `operateShutters.conf` (rolling codes
carry over), the same web UI and REST API, the same MQTT topics and Home Assistant discovery.

| Release file | For | CPU |
| --- | --- | --- |
| `somfy2mqtt-linux-arm64` | Raspberry Pi OS 64-bit: Pi 3, 4, 5, Zero 2 | any ARMv8 |
| `somfy2mqtt-linux-armv7` | Raspberry Pi OS 32-bit: Pi 2 and newer | any ARMv7 |
| `somfy2mqtt-rpi2-armv7` | Pi 2, 32-bit OS | Cortex-A7 |
| `somfy2mqtt-rpi3-arm64`, `-rpi3-armv7` | Pi 3, Zero 2 and Pi 2 v1.2, 64-bit or 32-bit OS | Cortex-A53 |
| `somfy2mqtt-rpi4-arm64`, `-rpi4-armv7` | Pi 4, 400, CM4, 64-bit or 32-bit OS | Cortex-A72 |
| `somfy2mqtt-rpi5-arm64`, `-rpi5-armv7` | Pi 5, 500, CM5, 64-bit or 32-bit OS | Cortex-A76 |
| `somfy2mqtt-linux-amd64` | PCs, with GPIO on a Pi (`GPIOHost`) | any x86-64 |
| container image | amd64, arm64 and arm/v7 (every Pi 2 to 5, 32-bit or 64-bit OS): Alpine, static, distroless, nonroot ([Running it](docs/running.md)) | |
| `somfy2mqtt-<version>.0.tgz` | the Helm chart for Kubernetes, for that image ([Kubernetes](docs/running.md#kubernetes)) | |

The `rpi*` files are made for the CPU of that board and may not run on an older one (the `rpi5` ones need ARMv8.2, which a Pi 3
or 4 does not have); the `linux-*` ones run on every board of their architecture. `uname -m` on the Pi says which OS you have:
`aarch64` (64-bit) or `armv7l` (32-bit). `SHA256SUMS` has the checksums.

## Start

You need Docker. Open the repository in its devcontainer, which has Rust and all the tools; its base image comes from
Docker Hardened Images, so run `docker login dhi.io` first (or set your mirror in `.env`). Outside it, the tasks need
[Task](https://taskfile.dev) (`task tools:install`).

```sh
task setup                       # makes .env
task validate                    # check all files: fmt, clippy, scripts, Dockerfiles, YAML, versions, secrets
task test                        # the Rust tests, and the scripts
task build                       # in the devcontainer: build/somfy2mqtt-* for every Raspberry Pi
task image:build                 # the container image somfy2mqtt:dev
task test:container              # start it, check the probes, stop it
```

Then on the Pi:

```sh
somfy2mqtt -c operateShutters.conf -auto -mqtt         # scheduler + web UI + MQTT
somfy2mqtt -c operateShutters.conf Living -up          # one-shot commands
```

`task --list` shows every task.

## Documentation

- [Use cases](docs/use-cases.md): what it is for, and the tests that show that it works
- [Decisions](docs/decisions.md): why it is built like this
- [Architecture](docs/architecture.md): the parts and how they work together, in diagrams
- [Using it](docs/using.md): the command line, the web UI, MQTT and Home Assistant, the schedule
- [Running it](docs/running.md): containers, Kubernetes with Helm, health probes, OpenTelemetry
- [Building it](docs/building.md): the binaries in the devcontainer, the container image
- [Tests](docs/testing.md): what is tested, and how to run it
- [Versions](docs/versions.md): new versions, releases
- [GitHub Actions](docs/ci.md): what runs when, variables and secrets

## GPIO

| Setup | How it is driven |
| --- | --- |
| Pi 1 to 5 | in Rust: the kernel GPIO character device (`/dev/gpiochip*`) directly; no `pigpiod`, no C library |
| `SOMFY_GPIO=pigpio`, or `PIGPIO_ADDR` / `PIGPIO_PORT` | `pigpiod` over its socket interface (a local one is started if not running) |
| `GPIOHost` + `pigpio` | `pigpiod` on another Pi |
| `GPIOHost` + `rgpio` | `rgpiod` on another Pi (any model, including Pi 5) |
| macOS / other (development) | no GPIO: commands are logged, nothing is transmitted |
| `GPIOLibrary = none` or `SOMFY_GPIO=none` | no GPIO on any host (CI, containers on a non-Pi machine) |

The waveform is timed in software, at real-time priority while a frame is sent when the process may have it (root, as in the
container). `pigpiod` times it by DMA; use `SOMFY_GPIO=pigpio` when frames go wrong on a busy Pi 1-4 (ADR-15). `RFBackend = cc1101` (transmitter)
and `RXGPIO` (CC1101 receiver for physical remotes) are supported as in the original.

## Differences from the Python version

* Every Pi uses the GPIO character device (`gpiocdev`), in Rust: no `pigpiod` (Pi 1-4) or lgpio (Pi 5). The RTS waveform is
  software-timed, as it was with lgpio; `SOMFY_GPIO=pigpio` uses `pigpiod` as before.
* One-shot commands (`-up`, `-down`, ...) no longer start the receiver; the integrations start only with `-auto`, `-duskdawn`, or
  when `-mqtt` is given. A one-shot `-up` / `-down` waits for the travel time so the final position is saved.
* SIGTERM is handled (graceful shutdown, MQTT `offline`), so containers stop cleanly.
* New: health probes and OpenTelemetry export ([Running it](docs/running.md)).
* The `/shutdown` web endpoint is gone. `UseHttps` is still not implemented (as before).
* Schedules are validated before they are written to the config file.
* `html/error.html` (the login form for `Password`) is included.
* The Home Assistant custom component of the original project talks to the same `/cmd/...` API and stays in Python (not here).

## Layout

```text
.env.example          settings; copy to .env
versions.env          pinned versions; rust-toolchain.toml has Rust
Taskfile.yml          tasks; they call scripts/
scripts/              bash scripts
validation/           settings of task validate: shellcheck, hadolint, yamllint, files without a schema
src/                  the Rust code, with its tests: rts (frames), shutter (rolling codes, positions), scheduler, sun,
                      webserver, mqtt, receiver, rf (433 MHz / CC1101), gpio (pigpio, rgpio, cdev), config,
                      health (probes), telemetry (OpenTelemetry)
html/                 the web UI
Containerfile         the container image
charts/somfy2mqtt/    the Helm chart for Kubernetes
certs/ca/             own CAs that the devcontainer trusts
tests/                unit tests of the scripts, the chart test, the container test
compose.yaml          the app, and the devcontainer with .devcontainer/
.github/              GitHub Actions
```

## Contribute

[CONTRIBUTING.md](CONTRIBUTING.md) has how to change something, and which checks to run.

## License

GNU General Public License v3, as the original project (see [LICENSE](LICENSE)). Amazon Echo works through Home Assistant
(ADR-19).
