# GitHub Actions

| Workflow | When | What |
| --- | --- | --- |
| `validate` | every pull request | `task validate`, the unit tests and the Rust tests |
| `names` | every pull request | the name of the branch and the title: [CONTRIBUTING.md](../CONTRIBUTING.md#names) |
| `build` | every pull request, and every merge to `main` | the binaries in the devcontainer, each started on a QEMU model of the CPU of its Raspberry Pi 2, 3, 4 or 5, the image for amd64 and arm64 and its test, when the code changes; `checks` waits for all jobs. A merge also makes a release with the Helm chart ([versions.md](versions.md#release)) |
| `versions` | every Monday | pull request with new versions |

The binaries are artifacts of the workflow run. The image is published on a merge, after its test, but only when
`IMAGE_REPOSITORY` is set. Without it, it is only built and tested.

## Set up once

1. Optional **variables**:

   | Variable | Value |
   | --- | --- |
   | `ENV_FILE` | contents of a `.env`, for example your mirrors and `IMAGE_REPOSITORY`. Not for secrets |

2. **Secrets**:

   | Secret | Value |
   | --- | --- |
   | `DHI_USERNAME`, `DHI_TOKEN` | a login for `dhi.io`, for the base of the devcontainer; not needed with a mirror in `REGISTRY_DHI_IO` |
   | `REGISTRY_USERNAME`, `REGISTRY_PASSWORD` | only for another registry than ghcr.io |
   | `VERSIONS_TOKEN` | optional: token for the versions pull request, so that `validate` runs on it |

3. For the `versions` workflow: allow GitHub Actions to create pull requests (*Settings > Actions > General*).
4. Import the rulesets of `.github/rulesets` (*Settings > Rules > Rulesets > New ruleset > Import a ruleset*), one per file.

The arm64 image builds on `ubuntu-24.04-arm` runners: no emulation, so the test starts the real image. In a private repository
those use your Actions minutes.
