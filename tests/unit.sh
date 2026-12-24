#!/usr/bin/env bash
# Tests of the scripts and the rules of the repository. They take a few seconds and need no Docker, Rust or network: cargo,
# curl, crane, docker and uname are fakes. The Rust code has its own tests: task test:rust.
#
#   tests/unit.sh
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/.."

TMP=$(mktemp -d)
trap 'rm -rf "$TMP"' EXIT
failed=0 count=0
pass() { count=$((count + 1)); }
fail() { failed=$((failed + 1)) count=$((count + 1)); printf 'FAIL  %s\n' "$1" >&2; [ -z "${2:-}" ] || printf '%s\n' "$2" >&2; }
equal() { if [ "$2" = "$3" ]; then pass; else fail "$1" "      expected: $2
      got:      $3"; fi; }

# A copy without the .env of the developer, so the result is the same for everybody
mkdir "$TMP/repo" "$TMP/bin"
cp -R scripts validation versions.env .env.example rust-toolchain.toml Containerfile compose.yaml vex.json "$TMP/repo/"
mkdir "$TMP/repo/.github" "$TMP/repo/.devcontainer" && cp -R .github/rulesets "$TMP/repo/.github/"
SHA=$(printf 'b%.0s' {1..64})
REAL_UNAME=$(command -v uname)

# --- fakes: they write down how they are called ------------------------------------------------------
cat > "$TMP/bin/cargo" <<'EOF'
#!/bin/bash
echo "cargo $* RUSTFLAGS=${RUSTFLAGS:-}" >> "$HOME/calls"
while [ $# -gt 0 ]; do [ "$1" != --target ] || target=$2; shift; done
mkdir -p "${CARGO_TARGET_DIR:-target}/$target/release"
echo "binary for $target${RUSTFLAGS:+ $RUSTFLAGS}" > "${CARGO_TARGET_DIR:-target}/$target/release/somfy2mqtt"
EOF
cat > "$TMP/bin/curl" <<'EOF'
#!/bin/bash
echo "curl $*" >> "$HOME/calls"
for url; do :; done
case $url in
  *missing*|*/tags/0.0.0) exit 22 ;;
  *) echo '{}' ;;
esac
EOF
cat > "$TMP/bin/crane" <<'EOF'
#!/bin/bash
echo "crane $*" >> "$HOME/calls"
[ "$1" != digest ] || { [ -z "${FAKE_NO_IMAGE:-}" ] || exit 1; echo "sha256:$FAKE_SHA"; }
EOF
cat > "$TMP/bin/gh" <<'EOF'
#!/bin/bash
echo "gh $*" >> "$HOME/calls"
case "$1 $2" in
  "repo view") echo owner/repo ;;
  "api repos/owner/repo/rulesets") printf 'protect-main\t42\nsomething-else\t7\n' ;;
esac
EOF
cat > "$TMP/bin/docker" <<'EOF'
#!/bin/bash
echo "docker $*" >> "$HOME/calls"
# buildx inspect: no builder yet; buildx build --metadata-file: the digest of what it pushed
case "$*" in *"buildx inspect"*) exit 1 ;; esac
while [ $# -gt 0 ]; do [ "$1" != --metadata-file ] || echo "{\"containerimage.digest\": \"sha256:$FAKE_SHA\"}" > "$2"; shift; done
exit 0
EOF
cat > "$TMP/bin/cosign" <<'EOF'
#!/bin/bash
echo "cosign $*" >> "$HOME/calls"
while [ $# -gt 0 ]; do [ "$1" != --predicate ] || cp "$2" "$HOME/vex.json"; shift; done
EOF
for tool in shellcheck hadolint yamllint; do
  # shellcheck disable=SC2016  # expanded by the fake
  printf '#!/bin/bash\necho "%s $*" >> "$HOME/calls"\n' "$tool" > "$TMP/bin/$tool"
done
cat > "$TMP/bin/uname" <<EOF
#!/bin/bash
case \$1 in
  -s) [ -z "\${FAKE_OS:-}" ] || { echo "\$FAKE_OS"; exit; } ;;
  -m) [ -z "\${FAKE_CPU:-}" ] || { echo "\$FAKE_CPU"; exit; } ;;
esac
exec $REAL_UNAME "\$@"
EOF
chmod +x "$TMP"/bin/*

# run <VAR=value...> -- <command>: in the copy, with only these settings
run() {
  local vars=()
  while [ "$1" != -- ]; do vars+=("$1"); shift; done
  shift
  rm -f "$TMP/calls"; touch "$TMP/calls"
  (cd "$TMP/repo" && env -i PATH="$TMP/bin:$PATH" HOME="$TMP" FAKE_SHA="$SHA" ${vars[@]+"${vars[@]}"} "$@" 2>&1)
}
# rejects <what> <part of the message> <VAR=value...> -- <command>
rejects() {
  local what=$1 message=$2 out; shift 2
  if out=$(run "$@"); then fail "accepted: $what" "$out"
  elif [[ $out == *"$message"* ]]; then pass
  else fail "$what: wrong message" "$out"; fi
}
called() { if grep -qF -- "$2" "$TMP/calls"; then pass; else fail "$1" "$(cat "$TMP/calls")"; fi; }
not_called() { if grep -qF -- "$2" "$TMP/calls"; then fail "$1" "$(cat "$TMP/calls")"; else pass; fi; }
pin() { sed -n "s/^$1=//p" "$TMP/repo/versions.env"; }

# --- the binaries (task build) -------------------------------------------------------------------------
out=$(run -- scripts/build.sh) || fail "build of the Raspberry Pi binaries" "$out"
called "cargo builds the 64-bit Raspberry Pi binary" "cargo build --release --locked --target aarch64-unknown-linux-gnu"
called "cargo builds the 32-bit Raspberry Pi binary" "cargo build --release --locked --target armv7-unknown-linux-gnueabihf"
equal "task build makes the binaries of both Raspberry Pi OS variants" "binary for aarch64-unknown-linux-gnu|binary for armv7-unknown-linux-gnueabihf" \
  "$(cat "$TMP/repo/build/somfy2mqtt-linux-arm64")|$(cat "$TMP/repo/build/somfy2mqtt-linux-armv7")"
run CARGO_FEATURES=otel-tls CARGO_TARGET_DIR="$TMP/linux" FAKE_CPU=x86_64 -- scripts/build.sh host >/dev/null || fail "build for the host"
called "the features of .env are built" "--target x86_64-unknown-linux-gnu --features otel-tls"
equal "a binary for the machine itself, from the target directory of the devcontainer" "binary for x86_64-unknown-linux-gnu" \
  "$(cat "$TMP/repo/build/somfy2mqtt-linux-amd64")"
rejects "a target that does not exist" "no target 'riscv64'" -- scripts/build.sh riscv64
equal "task build makes binaries for the CPU of a Raspberry Pi 2, 3, 4 and 5, for the OS variants they have" \
  "rpi2-armv7 rpi3-arm64 rpi3-armv7 rpi4-arm64 rpi4-armv7 rpi5-arm64 rpi5-armv7" "$(find "$TMP/repo/build" -name 'somfy2mqtt-rpi*' -exec basename {} \; | sed 's/somfy2mqtt-//' | sort | xargs)"
equal "the binary of a Raspberry Pi 5 is built for its Cortex-A76" "binary for aarch64-unknown-linux-gnu -C target-cpu=cortex-a76" \
  "$(cat "$TMP/repo/build/somfy2mqtt-rpi5-arm64")"
equal "the binary of a Raspberry Pi 2 is built for its Cortex-A7, 32-bit" "binary for armv7-unknown-linux-gnueabihf -C target-cpu=cortex-a7" \
  "$(cat "$TMP/repo/build/somfy2mqtt-rpi2-armv7")"
equal "the generic binary is built for no CPU in particular" "binary for aarch64-unknown-linux-gnu" "$(cat "$TMP/repo/build/somfy2mqtt-linux-arm64")"
if grep -qF "CARGO_TARGET_DIR=" scripts/build.sh && [ -e "$TMP/repo/target/cpu-cortex-a72/armv7-unknown-linux-gnueabihf/release/somfy2mqtt" ]; then pass
else fail "every CPU has its own target folder, so the builds do not undo each other"; fi

# --- the devcontainer --------------------------------------------------------------------------------
equal "in the devcontainer a command just runs" "hello" "$(run SOMFY_DEVCONTAINER=1 -- scripts/devcontainer.sh echo hello)"
not_called "in the devcontainer, no Docker" "docker"
run FAKE_OS=Linux -- scripts/devcontainer.sh scripts/build.sh pi >/dev/null || fail "devcontainer on Linux"
called "task build runs in the devcontainer service of .devcontainer/compose.yaml" \
  "docker compose --file .devcontainer/compose.yaml run --rm --build --quiet-build --no-TTY --interactive=false"
called "on Linux the files keep the owner of the caller" "--user $(id -u):$(id -g) --env HOME=/tmp devcontainer scripts/build.sh pi"
touch "$TMP/repo/.env"
run FAKE_OS=Linux -- scripts/devcontainer.sh true >/dev/null || fail "devcontainer with a .env"
called "the devcontainer gets the settings of the .env of the repository" "docker compose --file .devcontainer/compose.yaml --env-file .env run"
rm "$TMP/repo/.env"
equal "an editor gets the .env of the repository too" "ln -sf ../.env .devcontainer/.env compose.yaml" \
  "$(jq -r '.initializeCommand + " " + .dockerComposeFile' .devcontainer/devcontainer.json)"
equal "the compose.yaml of the app has no devcontainer" "somfy2mqtt" "$(yq -r '.services | keys | join(" ")' compose.yaml)"
run FAKE_OS=Darwin -- scripts/devcontainer.sh cargo test >/dev/null || fail "devcontainer on a Mac"
not_called "on a Mac Docker Desktop keeps the owner" "--user"
called "on a Mac the command runs after the socket gets the group docker" "devcontainer bash -c sudo chgrp docker /var/run/docker.sock"
# shellcheck disable=SC2016  # the text of the file
if grep -qF '${REGISTRY_DHI_IO:-dhi.io}/${DEVCONTAINER_BASE' .devcontainer/compose.yaml; then pass; else fail "the devcontainer uses the registry of .env"; fi
if grep -qF 'CARGO_TARGET_DIR: /workspaces/somfy2mqtt/target/linux' .devcontainer/compose.yaml; then pass
else fail "the devcontainer builds in target/linux, apart from the builds of the computer"; fi

# --- the container image -----------------------------------------------------------------------------
run REGISTRY_DOCKER_IO=m.test/docker -- scripts/image.sh build >/dev/null || fail "image build"
called "the image is built from the pinned base images" "--build-arg BASE_RUST=$(pin BASE_RUST) --build-arg BASE_ALPINE=$(pin BASE_ALPINE)"
called "the base images come from the mirror of .env" "--build-arg REGISTRY_DOCKER_IO=m.test/docker"
run ALPINE_MIRROR=https://m.test/apk CARGO_REGISTRY_MIRROR=sparse+https://m.test/cargo/ -- scripts/image.sh build >/dev/null || fail "image build with mirrors"
called "the packages in the image build come from the mirrors of .env" \
  "--build-arg ALPINE_MIRROR=https://m.test/apk --build-arg CARGO_REGISTRY_MIRROR=sparse+https://m.test/cargo/"
# shellcheck disable=SC2016  # the text of the file
if grep -qF 'image: ${IMAGE_REPOSITORY:-somfy2mqtt}:${IMAGE_TAG:-dev}' compose.yaml; then pass
else fail "compose.yaml runs the image of your registry"; fi
# the registry of a release (ADR-24): in GitHub Actions ghcr.io of the repository, unless .env names one
equal "in GitHub Actions a release goes to ghcr.io of the repository" "ghcr.io/owner/somfy2mqtt" \
  "$(run GITHUB_ACTIONS=true GITHUB_REPOSITORY=Owner/somfy2mqtt -- bash -c '. scripts/lib.sh; echo "$IMAGE_REPOSITORY"')"
equal "an IMAGE_REPOSITORY of .env wins" "r.test/somfy" \
  "$(run GITHUB_ACTIONS=true GITHUB_REPOSITORY=Owner/somfy2mqtt IMAGE_REPOSITORY=r.test/somfy -- bash -c '. scripts/lib.sh; echo "$IMAGE_REPOSITORY"')"
equal "outside GitHub Actions no registry by itself" "" "$(run GITHUB_REPOSITORY=Owner/somfy2mqtt -- bash -c '. scripts/lib.sh; echo "${IMAGE_REPOSITORY:-}"')"
run IMAGE_REPOSITORY=r.test/somfy GITHUB_REPOSITORY=Owner/somfy2mqtt -- scripts/image.sh release >/dev/null 2>&1 || fail "release with a source"
called "the image names the repository of its source, so ghcr.io links its package" \
  "--label org.opencontainers.image.source=https://github.com/Owner/somfy2mqtt --annotation index:org.opencontainers.image.source=https://github.com/Owner/somfy2mqtt"

# the multi-arch image of a release (ADR-23)
rejects "a release without a repository" "IMAGE_REPOSITORY is empty" -- scripts/image.sh release
image=$(run IMAGE_REPOSITORY=r.test/somfy REGISTRY_DOCKER_IO=m.test/docker -- scripts/image.sh release 2>/dev/null | tail -n 1)
called "one multi-arch image for every Raspberry Pi 2 to 5 and PCs: amd64, arm64 and arm/v7" \
  "--platform linux/amd64,linux/arm64,linux/arm/v7 --build-arg REGISTRY_DOCKER_IO=m.test/docker"
called "a release has an SBOM, by the pinned Syft of BuildKit" "--attest type=sbom,generator=m.test/docker/$(pin SBOM_SCANNER)"
called "a release has provenance" "--attest type=provenance,mode=min"
called "the binary has its crates in it, by the pinned cargo auditable" \
  "--build-arg CARGO_AUDITABLE=$(pin CARGO_AUDITABLE) --build-arg CARGO_AUDITABLE_SHA256_X86_64=$(pin CARGO_AUDITABLE_SHA256_X86_64)"
if grep -q '^cargo auditable build ' scripts/image-build.sh; then pass; else fail "the image is built with cargo auditable"; fi
called "a release is pushed by its digest only, without a tag" "--output type=image,name=r.test/somfy,push-by-digest=true,name-canonical=true,push=true"
called "a release is built by the pinned BuildKit" "--driver-opt image=m.test/docker/$(pin BUILDKIT)"
equal "a release gives the digest of the image" "r.test/somfy@sha256:$SHA" "$image"
run IMAGE_REPOSITORY=r.test/somfy -- scripts/image.sh pull "sha256:$SHA" armv7 >/dev/null || fail "image pull"
called "the test of a release pulls one platform of exactly that image" "docker pull --platform linux/arm/v7 r.test/somfy@sha256:$SHA"
called "and tests it as somfy2mqtt:dev" "docker tag r.test/somfy@sha256:$SHA somfy2mqtt:dev"
rejects "a tag without a release version" "is not a release version" IMAGE_REPOSITORY=r.test/somfy -- scripts/image.sh tag latest "sha256:$SHA"
rejects "a version with a dash, the old form" "is not a release version" IMAGE_REPOSITORY=r.test/somfy -- scripts/image.sh tag 202612-1 "sha256:$SHA"
rejects "a version yyyymm.index, the old form" "is not a release version" IMAGE_REPOSITORY=r.test/somfy -- scripts/image.sh tag 202612.0 "sha256:$SHA"
rejects "a tag without a digest" "is not a digest" IMAGE_REPOSITORY=r.test/somfy -- scripts/image.sh tag 2026.12.0 latest
run IMAGE_REPOSITORY=r.test/somfy -- scripts/image.sh tag 2026.12.0 "r.test/somfy@sha256:$SHA" >/dev/null || fail "image tag"
called "the tested image gets the version as its one tag" "crane tag r.test/somfy@sha256:$SHA 2026.12.0"
run IMAGE_REPOSITORY=r.test/somfy -- scripts/image.sh mark cccccccccccccccccccccccccccccccccccccccc "sha256:$SHA" >/dev/null || fail "image mark"
called "a tested image gets the tag of its commit" "crane tag r.test/somfy@sha256:$SHA sha-cccccccccccccccccccccccccccccccccccccccc"
rejects "a mark without a full commit" "is not a commit id" IMAGE_REPOSITORY=r.test/somfy -- scripts/image.sh mark main "sha256:$SHA"
equal "a release finds the tested image of its commit" "sha256:$SHA" "$(run IMAGE_REPOSITORY=r.test/somfy -- scripts/image.sh resolve cccccccccccccccccccccccccccccccccccccccc)"
called "by the tag of the commit" "crane digest r.test/somfy:sha-cccccccccccccccccccccccccccccccccccccccc"
rejects "no release of a commit that main did not build and test" "no tested image r.test/somfy:sha-cccccccccccccccccccccccccccccccccccccccc" \
  IMAGE_REPOSITORY=r.test/somfy FAKE_NO_IMAGE=1 -- scripts/image.sh resolve cccccccccccccccccccccccccccccccccccccccc
run IMAGE_REPOSITORY=r.test/somfy -- scripts/image.sh vex "sha256:$SHA" >/dev/null || fail "vex without statements"
not_called "no VEX while vex.json has no statements" "cosign"
cp vex.json "$TMP/repo/vex.json"
jq '.statements = [{"vulnerability": {"name": "CVE-2026-0001"}, "status": "not_affected", "justification": "vulnerable_code_not_in_execute_path"}]' \
  vex.json > "$TMP/repo/vex.json"
run IMAGE_REPOSITORY=r.test/somfy -- scripts/image.sh vex "sha256:$SHA" >/dev/null || fail "vex"
called "the VEX is a signed OpenVEX attestation of the image, by its digest" "cosign attest --yes --type openvex --predicate"
called "of exactly the image of the release" "r.test/somfy@sha256:$SHA"
equal "the VEX names the image as the product of every statement" "pkg:oci/somfy@sha256%3A$SHA?repository_url=r.test/somfy" \
  "$(jq -r '.statements[0].products[0]["@id"]' "$TMP/vex.json")"
equal "the VEX has only the fields of OpenVEX" "@context @id author statements timestamp version" \
  "$(jq -r 'keys | join(" ")' "$TMP/vex.json")"
run FAKE_CPU=x86_64 -- scripts/image.sh build somfy2mqtt:dev armv7 >/dev/null || fail "image build for armv7"
called "the image of a Pi 2 is built for linux/arm/v7, also on another machine" "build --file Containerfile --platform linux/arm/v7"
run FAKE_CPU=aarch64 -- scripts/image.sh build >/dev/null || fail "image build for this machine"
called "without an arch, the image of this machine" "--platform linux/arm64"
rejects "an image for a platform that is not there" "no image for 'riscv64'" -- scripts/image.sh build somfy2mqtt:dev riscv64

# --- versions ----------------------------------------------------------------------------------------
run -- scripts/validate.sh versions >/dev/null || fail "the pins of the repository agree"
run -- scripts/versions.sh update rust 9.8.7 >/dev/null || fail "versions.sh update rust"
equal "versions.sh update rust writes rust-toolchain.toml" 'channel = "9.8.7"' "$(grep '^channel' "$TMP/repo/rust-toolchain.toml")"
equal "and the image of that Rust, by digest" "library/rust:9.8.7-alpine3.23@sha256:$SHA" "$(pin BASE_RUST)"
equal "and the same in the Containerfile" "ARG BASE_RUST=library/rust:9.8.7-alpine3.23@sha256:$SHA" "$(grep '^ARG BASE_RUST=' "$TMP/repo/Containerfile")"
run -- scripts/versions.sh update alpine 3.23.9 >/dev/null || fail "versions.sh update alpine"
equal "versions.sh update alpine pins the image by digest" "library/alpine:3.23.9@sha256:$SHA" "$(pin BASE_ALPINE)"
run -- scripts/validate.sh versions >/dev/null || fail "the pins agree after an update"
rejects "a version that does not exist" "GitHub API request failed" -- scripts/versions.sh update rust 0.0.0
rejects "latest as a Rust version" "is not a version such as" -- scripts/versions.sh update rust latest
sed -i.bak 's/^ARG BASE_ALPINE=.*/ARG BASE_ALPINE=library\/alpine:3.20/' "$TMP/repo/Containerfile"
rejects "a Containerfile with other versions" "ARG BASE_ALPINE is not the one of versions.env" -- scripts/validate.sh versions
mv "$TMP/repo/Containerfile.bak" "$TMP/repo/Containerfile"
sed -i.bak 's/^channel = .*/channel = "1.0.0"/' "$TMP/repo/rust-toolchain.toml"
rejects "an image with another Rust than rust-toolchain.toml" "BASE_RUST is not Rust 1.0.0" -- scripts/validate.sh versions
mv "$TMP/repo/rust-toolchain.toml.bak" "$TMP/repo/rust-toolchain.toml"

# --- the settings of the checks (validation/) -------------------------------------------------------
run -- scripts/validate.sh scripts docker yaml >/dev/null || fail "validate with the settings of validation/"
called "shellcheck reads validation/shellcheckrc" "shellcheck --rcfile validation/shellcheckrc"
called "hadolint reads validation/hadolint.yaml" "hadolint --config validation/hadolint.yaml"
called "yamllint reads validation/yamllint.yaml" "yamllint --strict -c validation/yamllint.yaml"
if [ -z "$(find . -maxdepth 1 \( -name .hadolint.yaml -o -name .yamllint.yaml -o -name .shellcheckrc -o -name .schema-exceptions \))" ]; then
  pass
else fail "the settings of the checks are only in validation/"; fi
printf '{"a": 1}\n' > "$TMP/repo/validation/no-schema.json"
rejects "a file without a schema" "validation/no-schema.json: no schema" -- scripts/validate.sh schemas
rm "$TMP/repo/validation/no-schema.json"

# --- no secrets --------------------------------------------------------------------------------------
echo "[General]" > "$TMP/repo/operateShutters.conf"
rejects "the configuration of an installation is never committed" "operateShutters.conf must not be in Git" -- scripts/validate.sh secrets
rm "$TMP/repo/operateShutters.conf"
if grep -qx '!src' .dockerignore && grep -qx '\*' .dockerignore; then pass; else fail "the build context is an allowlist, without operateShutters.conf"; fi

# --- .env files --------------------------------------------------------------------------------------
# shellcheck disable=SC2016  # these are the literal contents of the file
printf '%s\n' '# comment' 'A=1' 'B="two words"' "C='x=y # z'" 'D=$(touch pwned)' 'E=file' > "$TMP/repo/test.env"
# shellcheck disable=SC2016
equal "load_env reads values and does not run them" '1|two words|x=y # z|$(touch pwned)|environment' \
  "$(run E=environment -- bash -c '. scripts/lib.sh; load_env test.env; echo "$A|$B|$C|$D|$E"')"
[ ! -e "$TMP/repo/pwned" ] || fail "load_env ran a command"

# --- rules of main (ADR-12) -----------------------------------------------------------------------
# a check that the ruleset requires but no workflow runs blocks every merge; a job that "checks" does not wait for is not required
required=$(jq -r '.rules[] | select(.type == "required_status_checks") | .parameters.required_status_checks[].context' \
  .github/rulesets/protect-main.json | sort | xargs)
always=$( { yq -r '.jobs | keys | .[]' .github/workflows/validate.yml; echo checks; echo names; } | sort | xargs)
equal "the ruleset of main requires the checks of every pull request" "$always" "$required"
# a binary of task build that the matrix does not build is not in the release
equal "the build makes every binary of task build, each in a job of its own" "$(bash -c '. scripts/lib.sh; target_names' | xargs)" \
  "$(yq -r '.jobs.binaries.strategy.matrix.target | join(" ")' .github/workflows/build.yml)"
jobs=$(yq -r '.jobs | keys | .[] | select(. != "checks")' .github/workflows/build.yml | sort | xargs)
equal "the job checks waits for every other job of the build" "$jobs" "$(yq -r '.jobs.checks.needs[]' .github/workflows/build.yml | sort | xargs)"
# scripts/rulesets.sh (ADR-22): the ruleset of the same name is updated, a new one created, others are left alone
run -- scripts/rulesets.sh >/dev/null || fail "rulesets.sh"
called "rulesets.sh updates the ruleset of main, by its id" "gh api --method PUT repos/owner/repo/rulesets/42 --input .github/rulesets/protect-main.json"
called "rulesets.sh creates the ruleset of the release tags" "gh api --method POST repos/owner/repo/rulesets --input .github/rulesets/protect-release-tags.json"
not_called "rulesets.sh leaves a ruleset without a file alone" "rulesets/7"
run -- scripts/rulesets.sh other/repo >/dev/null || fail "rulesets.sh for another repository"
called "rulesets.sh for the repository that is given" "gh api repos/other/repo/rulesets"

# --- release and publish (ADR-21, ADR-25) --------------------------------------------------------
# a merge builds the image once; a release promotes that tested image and builds nothing
equal "only the build of a merge builds the image of a release" "build.yml" \
  "$(grep -l 'scripts/image.sh release' .github/workflows/*.yml | xargs -n 1 basename | xargs)"
equal "the image of a merge is built once, and only for a merge" "push" \
  "$(yq -r '.jobs["image-build"].if' .github/workflows/build.yml | grep -o "== 'push'" | tr -d "=' ")"
equal "every platform of exactly that image is tested, by its digest" "amd64 arm64 armv7 image-build tests/container.sh" \
  "$(yq -r '.jobs["image-test"] | ([.strategy.matrix.include[].arch] | join(" ")) + " " + .needs + " " + (.steps[] | select(.name == "Test it") | .run)' .github/workflows/build.yml)"
equal "only a release after all tests marks the image as tested" "binaries image-test" \
  "$(yq -r '.jobs.release.needs | map(select(. == "binaries" or . == "image-test")) | join(" ")' .github/workflows/build.yml)"
# shellcheck disable=SC2016  # the literal text of the workflow
equal "the release marks the tested image with its commit" "1" "$(grep -c 'scripts/image.sh mark "$GITHUB_SHA" "$DIGEST"' .github/workflows/build.yml)"
# shellcheck disable=SC2016  # the literal text of the workflow
equal "a release promotes the tested image, and builds nothing" "0 1" \
  "$(grep -c 'image.sh \(release\|build\)\|docker build' .github/workflows/publish.yml) $(grep -c 'scripts/image.sh tag "$VERSION" "$DIGEST"' .github/workflows/publish.yml)"
# shellcheck disable=SC2016  # the literal text of the workflow
equal "a running build of main is never cancelled, so the newest merge gets a release" "\${{ github.event_name == 'pull_request' }}" \
  "$(yq -r '.concurrency["cancel-in-progress"]' .github/workflows/build.yml)"
# shellcheck disable=SC2016  # the literal text of the workflow
equal "a release lists every pull request since the previous one, at its commit" "1 1" \
  "$(grep -c -- '--target "$GITHUB_SHA"' .github/workflows/build.yml) $(grep -c -- '--generate-notes' .github/workflows/build.yml)"
equal "a published GitHub release publishes the images" "published" "$(yq -r '.on.release.types | join(" ")' .github/workflows/publish.yml)"
equal "the release of a merge publishes the images, after the release" "./.github/workflows/publish.yml release" \
  "$(yq -r '.jobs.publish | .uses + " " + ([.needs[] | select(. == "release")] | join(" "))' .github/workflows/build.yml)"
# shellcheck disable=SC2016  # the literal text of the workflow
equal "the release of a merge promotes the digest that was tested" '${{ needs.image-build.outputs.digest }}' \
  "$(yq -r '.jobs.publish.with.digest' .github/workflows/build.yml)"
equal "the VEX is signed by the identity of the workflow" "write write" \
  "$(yq -r '.jobs.promote.permissions["id-token"]' .github/workflows/publish.yml) $(yq -r '.jobs.publish.permissions["id-token"]' .github/workflows/build.yml)"

while IFS='|' read -r want branch title; do
  if out=$(tests/names.sh "$branch" "$title" 2>&1); then got=ok; else got=no; fi
  equal "names: $want for $branch, $title" "$want" "$got"
done <<'NAMES'
ok|feat/cc1101-receiver|feat(receiver): physical remotes through a CC1101
ok|chore/versions-update|chore: update versions
ok|dependabot/cargo/tokio-1.50.0|build: bump tokio from 1.49.0 to 1.50.0
no|Feat/CC1101|feat: cc1101
no|cc1101|feat: cc1101
no|versions/update|Update versions
no|feat/cc1101|feat:cc1101
no|feat/cc1101|feat: physical remotes through a CC1101 receiver, also on a Raspberry Pi 5
NAMES

# version.sh reads the tags, so it gets a repository of its own
git -C "$TMP/repo" init -q
git -C "$TMP/repo" -c user.name=test -c user.email=test@localhost -c commit.gpgsign=false commit -q --allow-empty -m test
for tag in 2026.12.0 2026.12.9 2026.12.10 v1.0.0 202612.12 2027.1.x 2027.1.5-rc 2027.1.07 2027.01.3 2027.10.4 2027.2.0; do
  git -C "$TMP/repo" -c tag.gpgsign=false tag "$tag"
done
equal "the next release is one higher, also after 9, and the old form yyyymm.index does not count" 2026.12.11 \
  "$(run -- scripts/version.sh 2026.12)"
equal "the first release of a month has index 0, other tags do not count" 2027.1.0 "$(run -- scripts/version.sh 2027.1)"
equal "after the release with index 0 comes 1" 2027.2.1 "$(run -- scripts/version.sh 2027.2)"
rejects "a month that does not exist" "" -- scripts/version.sh 2026.13
# cargo-version.sh changes the Cargo.toml and Cargo.lock of the copy
cp Cargo.toml Cargo.lock "$TMP/repo/"
equal "the crate in Git has the placeholder version 0.0.0, no release" "0.0.0 0.0.0" \
  "$(sed -n '3s/^version = "\(.*\)"$/\1/p' Cargo.toml) $(grep -A1 -x 'name = "somfy2mqtt"' Cargo.lock | sed -n 's/^version = "\(.*\)"$/\1/p')"
run -- scripts/cargo-version.sh 2026.12.3 >/dev/null || fail "cargo-version.sh"
equal "a release gives the crate its version, in Cargo.toml and Cargo.lock" "2026.12.3 2026.12.3" \
  "$(sed -n '3s/^version = "\(.*\)"$/\1/p' "$TMP/repo/Cargo.toml") $(grep -A1 -x 'name = "somfy2mqtt"' "$TMP/repo/Cargo.lock" | sed -n 's/^version = "\(.*\)"$/\1/p')"
equal "only the version of the crate changes, not that of a dependency" "2 2" \
  "$(diff Cargo.toml "$TMP/repo/Cargo.toml" | grep -c '^[<>]') $(diff Cargo.lock "$TMP/repo/Cargo.lock" | grep -c '^[<>]')"
rejects "the crate gets no version that is no release version" "is not a release version" -- scripts/cargo-version.sh 202612.3
# for a merge only, and before the build: binaries, then image-build
# shellcheck disable=SC2016  # the literal text of the workflow
equal "a merge builds the binaries and the image with the version of its release" "true true" \
  "$(yq -r '[.jobs.binaries, .jobs["image-build"]] | map(.steps | to_entries
     | ([.[] | select(.value.run == "scripts/cargo-version.sh \"$VERSION\"" and .value.if == "github.event_name == '\''push'\''")][0].key) as $v
     | ([.[] | select(.value.name // "" | test("^(Build the binary|One multi-arch build)"))][0].key) as $b
     | (($v != null) and ($b != null) and ($v < $b))) | join(" ")' .github/workflows/build.yml)"
rejects "a month with a leading zero, which is no SemVer" "" -- scripts/version.sh 2027.01
semver='^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$'
if [[ $(run -- scripts/version.sh) =~ $semver ]]; then pass
else fail "the version of this month is a SemVer version, for Cargo and Helm" "$(run -- scripts/version.sh)"; fi

# --- use cases ---------------------------------------------------------------------------------------
# docs/use-cases.md: every use case names a test and a decision, and those exist
missing=$(awk '/^## UC-/ { if (name && !(t && d)) print name; name = $0; t = d = 0 } /^- `(tests|src)\// { t++ } /Design: ADR-/ { d++ }
  END { if (!(t && d)) print name }' docs/use-cases.md)
equal "every use case names a test and a decision" "" "$missing"
named='^- .((tests|src)/[^ ]+).: "(.+)"$'
while IFS= read -r line; do
  if [[ $line =~ $named ]] && grep -qF -- "${BASH_REMATCH[3]}" "${BASH_REMATCH[1]}"; then pass
  else fail "docs/use-cases.md names a test that does not exist" "$line"; fi
done < <(grep -E '^- .(tests|src)/' docs/use-cases.md)
while IFS= read -r adr; do
  if grep -q "^## $adr: " docs/decisions.md; then pass; else fail "docs/decisions.md has no $adr"; fi
done < <(grep -ohE 'ADR-[0-9]+' docs/*.md AGENTS.md | sort -u)

if log=$(python3 docs/tooling/check_calm.py docs 2>&1); then pass; else fail "the architecture is valid and its pages are up to date" "$log"; fi

[ "$failed" = 0 ] || { echo "$failed of $count unit tests failed" >&2; exit 1; }
echo "OK    $count unit tests"
