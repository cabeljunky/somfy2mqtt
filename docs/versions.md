# Versions

| File | What |
| --- | --- |
| `rust-toolchain.toml` | the Rust of every build, with its components and targets |
| `versions.env` | the base images of the `Containerfile` (Rust on Alpine, Alpine) and QEMU for the arm/v7 test (`BINFMT`), by digest |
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
with the binaries, `SHA256SUMS` and the Helm chart `somfy2mqtt-<version>.0.tgz` (ADR-13, ADR-16). With `IMAGE_REPOSITORY`, the
images get the same version, for amd64, arm64 and arm/v7, and the chart goes to `oci://CHART_REPOSITORY` and runs that image.
The images come from the workflow `publish`, which builds and tests them again from the tag of the release, some minutes after
it (ADR-21); a GitHub release made by hand gets its images the same way. When a build or a test fails, there is no tag and no
release.

The version is `yyyymm.index`, such as `202612.0`: the year and month (UTC), a dot, and an index that starts at 0 in every
month (ADR-14).
`scripts/version.sh` prints the next one, from the tags that your clone has.

- Every change to `main` is a release, also one with only documentation.
- `main` only takes reviewed pull requests whose checks passed, as one squashed commit: see
  [CONTRIBUTING.md](../CONTRIBUTING.md#rules-of-main). Only GitHub Actions makes the tags of a release, and nobody can move them.
- The rules are in `.github/rulesets`. Put them on GitHub with `task rulesets:apply` (`gh`, an admin login), and again after
  every change to them (ADR-22). When a job is added to the build, add it to the `needs` of the job `checks`: `tests/unit.sh`
  fails until it is there.
