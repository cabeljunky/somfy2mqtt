# Building it

## The binaries

You need Docker: the devcontainer has Rust, the linkers of both Raspberry Pi OS variants and every tool (ADR-9).

```sh
task build                        # the Raspberry Pi binaries: linux-arm64, linux-armv7, rpi2-armv7, rpi3-*, rpi4-*, rpi5-*
task build -- rpi4-arm64          # one: for the Cortex-A72 of a Pi 4, on Raspberry Pi OS 64-bit
task build -- host                # for the machine that runs Docker
task build -- all                 # all of them, and linux-amd64
task shell -- cargo build --release --features otel-tls    # any command in the devcontainer
```

`task build` runs `scripts/build.sh` in the devcontainer (`scripts/devcontainer.sh`), or directly when you are in it. The image is
built on first use, from `.devcontainer/Dockerfile` and the base of `.env`; pulling from `dhi.io` needs `docker login dhi.io`.
Builds of the devcontainer go to `target/linux/`, the cargo cache too, so they do not mix with builds on your computer. Extra
cargo features: `CARGO_FEATURES` in `.env`.

Which binary for which Pi: see the [README](../README.md). The `rpi*` ones are built with `-C target-cpu` for the CPU of
that board, each in its own folder `target/.../cpu-<cpu>`, so the builds do not undo each other. Copy it with `html/`
(or set `-html` / `SOMFY_HTML_DIR`). It needs no Python, no `pigpiod` and no pigpio library.

On the Pi itself, or on your computer for development, `cargo build --release` works too: `rust-toolchain.toml` sets the version.

## The container image

```sh
task image:build                  # somfy2mqtt:dev, for the architecture of this machine
task test:container               # its files, the probes and a graceful stop
```

`scripts/image.sh` builds the `Containerfile` with the pinned bases of `versions.env` and the mirror of `.env`. It is distroless
(ADR-3): [Running it](running.md).

## The devcontainer in an editor

Open the repository in its devcontainer (VS Code: *Reopen in Container*): the same image and settings, from `.devcontainer/compose.yaml`, with the `.env` of the repository. The
tasks of `Taskfile.yml` are in the Task extension. The web UI of a development run listens on port 8080: set `HTTPPort = 8080` in
`operateShutters.conf`, as `vscode` cannot use port 80. Without a Pi, set `SOMFY_GPIO=none`.
