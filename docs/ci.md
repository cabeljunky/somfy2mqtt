# GitHub Actions

| Workflow | When | What |
| --- | --- | --- |
| `validate` | every pull request | `task validate`, the unit tests and the Rust tests |
| `names` | every pull request | the name of the branch and the title: [CONTRIBUTING.md](../CONTRIBUTING.md#names) |
| `build` | every pull request, and every merge to `main` | the binaries in the devcontainer, one job per binary, each started on a QEMU model of the CPU of its Raspberry Pi 2, 3, 4 or 5, for a pull request the image of amd64, arm64 and arm/v7 and its test, when the code changes; for a merge one multi-arch image with SBOM and provenance, pushed by digest, and every platform of it tested (ADR-25); `checks` waits for all jobs. A merge also makes a release with the Helm chart ([versions.md](versions.md#release)), tags the tested image `sha-<commit>`, then calls `publish` |
| `publish` | a published GitHub release, the release of a merge, or by hand with a version | promotes the tested image of the release's commit, builds nothing: the tag `<version>` and a signed VEX (ADR-21, ADR-23, ADR-25) |
| `versions` | every Monday | pull request with new versions |

The binaries are artifacts of the workflow run, `binary-<name>`; the release checks that every one is there and adds
`SHA256SUMS`. Every job of the matrix builds the devcontainer itself. The image of a merge goes to ghcr.io of the repository,
or to the `IMAGE_REPOSITORY` of `ENV_FILE` (ADR-24), first only by digest; after all tests it is `sha-<commit>`, and the
release promotes exactly that image to `<version>` (ADR-25). A GitHub release made by hand is promoted the same way, from
the `sha-<commit>` of its commit: only a commit that the build of `main` built and tested can have an image. The chart goes
next to it. A new package on ghcr.io can start as private: check its visibility under *Packages*. When the promotion fails,
run *Actions > publish > Run workflow* with the version of the release.

## Set up once

1. Optional **variables**:

   | Variable | Value |
   | --- | --- |
   | `ENV_FILE` | contents of a `.env`, for example your mirrors and `IMAGE_REPOSITORY` (default in Actions: ghcr.io of the repository). Not for secrets |

2. **Secrets**:

   | Secret | Value |
   | --- | --- |
   | `DHI_USERNAME`, `DHI_TOKEN` | a login for `dhi.io`, for the base of the devcontainer; not needed with a mirror in `REGISTRY_DHI_IO` |
   | `REGISTRY_USERNAME`, `REGISTRY_PASSWORD` | only for another registry than ghcr.io |
   | `VERSIONS_TOKEN` | optional: token for the versions pull request, so that `validate` runs on it |

3. For the `versions` workflow: allow GitHub Actions to create pull requests (*Settings > Actions > General*).
4. Put the rulesets of `.github/rulesets` on GitHub: `task rulesets:apply`, with `gh auth login` as an admin of the repository
   (ADR-22). Run it again after every change to them.

The arm64 image builds on `ubuntu-24.04-arm` runners: no emulation, so the test starts the real image. In a private repository
those use your Actions minutes.
