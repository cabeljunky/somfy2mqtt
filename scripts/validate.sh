#!/usr/bin/env bash
# Check the files of this repository against the standards we use. Needs no network, except "docker" and the first "rust".
#
#   scripts/validate.sh [check...]    all checks, or only the ones you name:
#
#   rust        cargo fmt, and clippy without warnings: default features, no features, and the Raspberry Pi target
#   scripts     shellcheck on every shell script
#   docker      hadolint and docker build --check on the Containerfile and the Dockerfiles
#   yaml        yamllint on every YAML file
#   workflows   actionlint on the GitHub workflows
#   schemas     every YAML and JSON file names its schema (validation/schema-exceptions has the others)
#   chart       helm lint of charts/somfy2mqtt, also with every option on
#   versions    versions.env, rust-toolchain.toml, the Containerfile and tools.txt: pinned, and the same everywhere
#   certs       certs/ca: valid CA certificates
#   secrets     no private keys, .env or operateShutters.conf that Git would commit
#
# The settings of the checks are in validation/.
# shellcheck source=lib.sh
. "$(dirname "$0")/lib.sh"

# files [name pattern...]: files that are in Git or would be added (all files when this is not a Git checkout)
files() {
  local p names=()
  if git rev-parse --is-inside-work-tree >/dev/null 2>&1; then git ls-files --cached --others --exclude-standard -- "$@"; return; fi
  for p in "${@:-*}"; do names+=(-o -name "$p"); done
  find . \( -path ./build -o -path ./target -o -path ./.git -o -path ./.task -o -path ./.env -o -path ./docs/tooling/.build \) -prune \
    -o -type f \( "${names[@]:1}" \) -print | sed 's#^\./##'
}

check_rust() {
  require cargo
  cargo fmt --check
  cargo clippy --locked --all-targets --quiet -- -D warnings
  cargo clippy --locked --all-targets --quiet --no-default-features -- -D warnings
  # the Linux code of a Raspberry Pi: GPIO character device, spidev, CC1101
  cargo clippy --locked --all-targets --quiet --target aarch64-unknown-linux-gnu -- -D warnings
}
check_scripts() { require shellcheck; shellcheck --rcfile validation/shellcheckrc -x scripts/*.sh tests/*.sh docs/tooling/*.sh .githooks/pre-commit start.sh installService.sh; }
check_docker() {
  local f out base
  require hadolint docker
  hadolint --config validation/hadolint.yaml Containerfile .devcontainer/Dockerfile
  # the check only needs some base image: not dhi.io, so it works without a login
  base=$(image_from docker.io "$BASE_ALPINE")
  for f in Containerfile .devcontainer/Dockerfile; do
    out=$(docker buildx build --check --file "$f" --build-arg "BASE_IMAGE=$base" . 2>&1) ||
      { printf '%s\n' "$out" >&2; die "$f: docker build --check failed"; }
  done
}
check_yaml() { require yamllint; files '*.yaml' '*.yml' | tr '\n' '\0' | xargs -0 yamllint --strict -c validation/yamllint.yaml; }
check_chart() { scripts/chart.sh lint >/dev/null; }
check_workflows() { require actionlint; actionlint .github/workflows/*.yml; }
check_schemas() {
  local f p bad=0 skip
  while IFS= read -r f; do
    skip=0
    while IFS= read -r p; do
      # shellcheck disable=SC2053  # the pattern of the file is a glob
      [[ $p =~ ^(#|$) ]] || [[ $f != $p ]] || skip=1
    done < validation/schema-exceptions
    [ "$skip" = 0 ] || continue
    # shellcheck disable=SC2016  # a literal $schema
    case $f in
      *.json) grep -q '"\$schema"' "$f" ;;
      *) grep -q '^# yaml-language-server: \$schema=' <<< "$(head -n 3 "$f")" ;;
    esac || { err "$f: no schema (\$schema, or # yaml-language-server: \$schema=...); or add it to validation/schema-exceptions"; bad=1; }
  done < <(files '*.yaml' '*.yml' '*.json')
  [ "$bad" = 0 ]
}
check_versions() {
  local var image digest='@sha256:[0-9a-f]{64}$'
  [[ $(toolchain) =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || die "rust-toolchain.toml: channel is not a version such as 1.100.1: '$(toolchain)'"
  for var in BASE_RUST BASE_ALPINE BINFMT BUILDKIT SBOM_SCANNER; do
    image=${!var}
    [[ $image =~ ^[a-z0-9/._-]+:[A-Za-z0-9._-]+$digest ]] || die "versions.env: $var is not pinned by digest: '$image'"
  done
  [[ $BASE_RUST == library/rust:"$(toolchain)"-* ]] ||
    die "versions.env: BASE_RUST is not Rust $(toolchain) of rust-toolchain.toml: $BASE_RUST"
  [[ $CARGO_AUDITABLE_SHA256_X86_64$CARGO_AUDITABLE_SHA256_AARCH64 =~ ^[0-9a-f]{128}$ ]] ||
    die "versions.env: CARGO_AUDITABLE has no checksums"
  for var in BASE_RUST BASE_ALPINE CARGO_AUDITABLE CARGO_AUDITABLE_SHA256_X86_64 CARGO_AUDITABLE_SHA256_AARCH64; do
    [ "$(arg_default Containerfile "$var")" = "${!var}" ] || die "Containerfile: ARG $var is not the one of versions.env (task versions:update)"
  done
  ! grep -vE '^(#|$)' scripts/tools.txt | awk '$3 != "pip" && ($6 !~ /^[0-9a-f]{64}$/ || $7 !~ /^[0-9a-f]{64}$/)' | grep . ||
    die "scripts/tools.txt: checksum missing (scripts/tools.sh checksums)"
}
check_certs() {
  local crt
  require openssl
  for crt in certs/ca/*; do
    case $crt in
      certs/ca/README.md) continue ;;
      *.crt) ;;
      *) die "$crt: only .crt files (PEM) are used; rename or remove it" ;;
    esac
    [ "$(grep -c 'BEGIN CERTIFICATE' "$crt")" = 1 ] || die "$crt: needs exactly one PEM certificate per file"
    [[ $(openssl x509 -in "$crt" -noout -ext basicConstraints 2>/dev/null) == *CA:TRUE* ]] || die "$crt: not a CA certificate"
    openssl x509 -in "$crt" -noout -checkend 0 >/dev/null || die "$crt: expired"
  done
}
check_secrets() {
  local f bad=0
  while IFS= read -r f; do
    case $f in
      .env|*/.env) err "$f must not be in Git"; bad=1 ;;
      operateShutters.conf|*/operateShutters.conf) err "$f must not be in Git: it has the rolling codes and the MQTT password"; bad=1 ;;
      *) ! grep -qE -- '^-----BEGIN ([A-Z]+ )*PRIVATE KEY-----' "$f" 2>/dev/null || { err "$f: private key"; bad=1; } ;;
    esac
  done < <(files)
  [ "$bad" = 0 ]
}

CHECKS=(rust scripts docker yaml workflows schemas chart versions certs secrets)
[ $# -gt 0 ] || set -- "${CHECKS[@]}"
failed=()
for check in "$@"; do
  in_list "$check" "${CHECKS[@]}" || usage
  # a new shell per check, so set -e works in it
  if [ "${VALIDATE_ONE:-}" = 1 ]; then "check_$check"; continue; fi
  if VALIDATE_ONE=1 "$0" "$check"; then ok "validate: $check"; else err "validate: $check"; failed+=("$check"); fi
done
[ ${#failed[@]} -eq 0 ] || die "failed: ${failed[*]}"
