# check=skip=InvalidDefaultArgInFrom
# Devcontainer with every tool the scripts need and the Rust of rust-toolchain.toml, with the linkers of both Raspberry Pi
# OS variants, on a Docker Hardened Image (DHI). BASE_IMAGE comes from .env through compose.yaml:
# REGISTRY_DHI_IO/DEVCONTAINER_BASE. task build runs the builds in it (scripts/devcontainer.sh).
ARG BASE_IMAGE
FROM ${BASE_IMAGE}

# Your own artifact registry (.env, ADR-6): see .env.example. Empty: the public ones.
ARG GITHUB_MIRROR=https://github.com
ARG DEBIAN_MIRROR=""
ARG CARGO_REGISTRY_MIRROR=""
ARG RUSTUP_DIST_SERVER=""
ARG PIP_INDEX_URL=""
ARG HELM_MIRROR=""
SHELL ["/bin/bash", "-euo", "pipefail", "-c"]

# own CAs, for mirrors with a private certificate
COPY certs/ca/ /usr/local/share/ca-certificates/
# python3-venv: yamllint; docker: the host's Docker through the mounted socket; gcc and the libc of the other
# architectures: the linkers of the targets of scripts/build.sh (the gcc of the machine is the one of its own architecture)
RUN rm -f /usr/local/share/ca-certificates/README.md \
 && update-ca-certificates \
 && if [ -n "$DEBIAN_MIRROR" ]; then \
      sed -i "s#http://deb.debian.org#${DEBIAN_MIRROR%/}#g" /etc/apt/sources.list.d/debian.sources; \
    fi \
 && pkgs=(python3-venv openssl docker-cli gcc libc6-dev pkg-config gcc-arm-linux-gnueabihf libc6-dev-armhf-cross qemu-user) \
 && case $(dpkg --print-architecture) in \
      arm64) pkgs+=(gcc-x86-64-linux-gnu libc6-dev-amd64-cross) ;; \
      *) pkgs+=(gcc-aarch64-linux-gnu libc6-dev-arm64-cross) ;; \
    esac \
 && apt-get update \
 && apt-get install -y --no-install-recommends "${pkgs[@]}" \
 && ldconfig \
 && rm -rf /var/lib/apt/lists/* \
 && groupadd -f docker \
 && usermod -aG docker vscode

COPY scripts/ /tmp/tools/scripts/
# PIP_INDEX_URL is read by pip (yamllint), RUSTUP_DIST_SERVER by tools.sh (rustup-init) and rustup, HELM_MIRROR by tools.sh
RUN if [ -n "$PIP_INDEX_URL" ]; then export PIP_INDEX_URL; else unset PIP_INDEX_URL; fi \
 && touch /tmp/tools/.env.example \
 && GITHUB_MIRROR="$GITHUB_MIRROR" RUSTUP_DIST_SERVER="$RUSTUP_DIST_SERVER" HELM_MIRROR="$HELM_MIRROR" \
    /tmp/tools/scripts/tools.sh install --pinned --dir /usr/local/bin \
 && install -d /usr/local/lib/docker/cli-plugins \
 && ln -s /usr/local/bin/docker-buildx /usr/local/lib/docker/cli-plugins/docker-buildx \
 && rm -rf /tmp/tools

# Rust, at the version of rust-toolchain.toml, with its components and targets. Any user can run it: the toolchain is
# only read. The cargo cache and the build output are in the workspace (compose.yaml), so a build of the devcontainer does
# not mix with a build on the computer.
ENV RUSTUP_HOME=/usr/local/rustup \
    PATH=/usr/local/cargo/bin:$PATH \
    CARGO_TARGET_AARCH64_UNKNOWN_LINUX_GNU_LINKER=aarch64-linux-gnu-gcc \
    CARGO_TARGET_ARMV7_UNKNOWN_LINUX_GNUEABIHF_LINKER=arm-linux-gnueabihf-gcc \
    CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_LINKER=x86_64-linux-gnu-gcc \
    SOMFY_DEVCONTAINER=1
COPY rust-toolchain.toml /tmp/rust/
# rustup reads rust-toolchain.toml in the folder where it runs
WORKDIR /tmp/rust
RUN if [ -n "$RUSTUP_DIST_SERVER" ]; then export RUSTUP_DIST_SERVER; else unset RUSTUP_DIST_SERVER; fi \
 && CARGO_HOME=/usr/local/cargo rustup-init -y --no-modify-path --profile minimal --default-toolchain none \
 && CARGO_HOME=/usr/local/cargo rustup toolchain install \
 && CARGO_HOME=/usr/local/cargo rustup default "$(sed -nE 's/^channel = "(.*)"$/\1/p' rust-toolchain.toml)" \
 && rm -rf /tmp/rust /usr/local/bin/rustup-init /usr/local/rustup/downloads /usr/local/rustup/tmp \
 && chmod -R a+rX /usr/local/rustup /usr/local/cargo
WORKDIR /
# The crates through your mirror: cargo reads the config of every folder above the workspace (/workspaces/somfy2mqtt)
RUN install -d -m 0755 /workspaces/.cargo \
 && if [ -n "$CARGO_REGISTRY_MIRROR" ]; then \
      printf '[source.crates-io]\nreplace-with = "mirror"\n\n[source.mirror]\nregistry = "%s"\n' "$CARGO_REGISTRY_MIRROR" \
        > /workspaces/.cargo/config.toml; \
    fi

# uid of vscode in the DHI image
USER 1000

# Claude Code, with its native installer. Not pinned: it updates itself. ~/.claude is a volume (compose.yaml), so the
# login and the settings stay when the devcontainer is made again.
ENV PATH=/home/vscode/.local/bin:$PATH
RUN curl -fsSL https://claude.ai/install.sh | bash \
 && mkdir -p /home/vscode/.claude
