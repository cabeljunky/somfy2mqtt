# Versions

| File | What |
| --- | --- |
| `rust-toolchain.toml` | the Rust of every build, with its components and targets |
| `versions.env` | the base images of the `Containerfile` (Rust on Alpine, Alpine), QEMU for the arm/v7 test (`BINFMT`), BuildKit and its SBOM scanner for a release (`BUILDKIT`, `SBOM_SCANNER`), by digest; `cargo auditable` by checksum |
| `Containerfile` | the same as defaults of its `ARG`s: `task validate -- versions` checks that they agree |
| `scripts/tools.txt` | the tools of the devcontainer and CI, and rustup, with checksums |
| `Cargo.lock` | the crates: Dependabot updates them |

```sh
task versions:check                              # pinned and latest versions
task versions:update                             # update everything
task versions:update -- rust                     # only one: rust, alpine, tools
task versions:update -- rust 1.100.1             # a certain version
```

Every Monday the `versions` workflow opens a pull request with the updates. Dependabot does the GitHub Actions and the crates.

## Release

Merge to `main`. GitHub Actions builds the binaries and the image, tests them, then tags the commit and makes a GitHub release
with the binaries, `SHA256SUMS` and the Helm chart `somfy2mqtt-<version>.tgz` (ADR-13, ADR-16). The image is built
once, by that build: one multi-arch image for amd64, arm64 and arm/v7, pushed by digest, every platform of it tested, then
tagged `sha-<commit>`. The workflow `publish` promotes exactly that image to `<version>`, with its VEX, and builds nothing
(ADR-21, ADR-23, ADR-25). It goes to ghcr.io of the repository, or to the
`IMAGE_REPOSITORY` of `ENV_FILE` (ADR-24); the chart goes next to it, to `oci://CHART_REPOSITORY`, and runs that image. A
GitHub release made by hand gets the tested image of its commit the same way. When a build or a test fails, there is no tag and no release.
Merges in quick succession share one release (ADR-29): GitHub cancels a run that waits when a newer one comes, so the newest
runs, and its release holds the merges before it; its notes list every pull request since the previous release.

The version is `yyyy.m.index`, such as `2026.12.0`: the year, the month (UTC) without a leading zero (`2027.1.0`), and an
index that starts at 0 in every month (ADR-30). It is a SemVer version, so Cargo, Helm and the container tags take it as it
is: the chart of a release has the same version, and so has the crate: `scripts/cargo-version.sh` puts it in `Cargo.toml`
and `Cargo.lock` before the build of a merge, so the binaries and the image say it (ADR-31). In Git it is `0.0.0`. The releases before it are `yyyymm.index`, such as `202612.4`.
`scripts/version.sh` prints the next one, from the tags that your clone has.

### SBOM, provenance and VEX

The image of a release is one multi-arch image, `IMAGE_REPOSITORY:<version>`, for amd64, arm64 and arm/v7 (ADR-23). Every
platform has an SBOM (SPDX) of only what is in the image: the crates of the binary and the two Alpine packages
`ca-certificates-bundle` and `tzdata`; and
provenance (SLSA), as attestations in the image. The VEX of `vex.json` is attached with cosign, signed by the publish workflow:

```sh
docker buildx imagetools inspect IMAGE_REPOSITORY:<version> --format '{{ json (index .SBOM "linux/arm64").SPDX }}'
docker buildx imagetools inspect IMAGE_REPOSITORY:<version> --format '{{ json .Provenance }}'
cosign verify-attestation --type openvex IMAGE_REPOSITORY:<version> \
  --certificate-identity-regexp '^https://github.com/<owner>/somfy2mqtt/.github/workflows/publish.yml@' \
  --certificate-oidc-issuer https://token.actions.githubusercontent.com
trivy image --vex oci IMAGE_REPOSITORY:<version>        # leaves out what the VEX says does not apply
```

A statement in `vex.json` (OpenVEX 0.2.0), for a vulnerability that a scanner reports but that does not apply; the product,
the image of the release, is filled in when it is published. Without statements a release has no VEX.

```json
{ "vulnerability": { "name": "CVE-2026-12345" }, "status": "not_affected",
  "justification": "vulnerable_code_not_in_execute_path", "impact_statement": "somfy2mqtt does not use ..." }
```

- Every change to `main` is a release, also one with only documentation.
- `main` only takes reviewed pull requests whose checks passed, as one squashed commit: see
  [CONTRIBUTING.md](../CONTRIBUTING.md#rules-of-main). Only GitHub Actions makes the tags of a release, and nobody can move them.
- The rules are in `.github/rulesets`. Put them on GitHub with `task rulesets:apply` (`gh`, an admin login), and again after
  every change to them (ADR-22). When a job is added to the build, add it to the `needs` of the job `checks`: `tests/unit.sh`
  fails until it is there.
