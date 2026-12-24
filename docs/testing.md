# Tests

| Command | What it tests | Time |
| --- | --- | --- |
| `task validate` | the files: cargo fmt and clippy, shellcheck, hadolint, yamllint, actionlint, schemas, helm lint, versions, no secrets | a minute, the first time more |
| `task test:rust` | the Rust code, with and without OpenTelemetry: `cargo test` | seconds after the first build |
| `task test:unit` | the scripts, with fakes for cargo, Docker and the network; the rules of the repository | seconds |
| `task test:chart` | the Helm chart: what it renders for the values that matter, its schema, a release package; no Kubernetes | seconds |
| `task test:binaries` | every binary of `build/` starts on a QEMU model of the CPU of its Pi 2, 3, 4 or 5 (after `task build -- all`) | a minute |
| `task test:container -- [image]` | a built image: its files, then it starts, answers the probes and stops cleanly | about a minute |

The settings of `task validate` are in `validation/`: `shellcheckrc`, `hadolint.yaml`, `yamllint.yaml`, and `schema-exceptions`
for the files that cannot name their schema. `.editorconfig` stays in the root, where editors look for it.

`task test` runs the Rust tests, the unit tests and the chart test. Run `task validate` and `task test` for every change. GitHub runs all of them
on a pull request that changes the code ([ci.md](ci.md)), and builds the binaries in the devcontainer.

The Rust tests are next to the code, in `#[cfg(test)]` modules. They replace the GPIO, `pigpiod`, the radio, the MQTT broker
and the OpenTelemetry collector by fakes, and compare frames and configuration with those of the Python version.

## What is not tested

- The hardware: there is no Raspberry Pi, transmitter, receiver or shutter in the tests or in GitHub Actions.
- A real MQTT broker and Home Assistant: the tests check the messages that go to them. Amazon Echo goes through Home Assistant.
- Kubernetes: `tests/chart.sh` checks what the chart renders, not a cluster; the chart uses the same probes as the container test.
- A real mirror or registry of your own: the builds were tried by hand with one that does not exist, and fail there.
