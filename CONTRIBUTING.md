# Contributing

somfy2mqtt is free software under the [GNU GPL v3](LICENSE), like the original Pi-Somfy: what you contribute is under that
licence too.

## Change something

1. Make a branch.
2. Look in the [use cases](docs/use-cases.md) and [decisions](docs/decisions.md) what your change belongs to. Something
   new gets a use case with a test; another choice gets a new decision.
3. Make the change. [AGENTS.md](AGENTS.md) has the rules; they are for people too.
4. Does a part, a connection or a flow change? Then change the [architecture](docs/architecture.md#change-it) too.
5. Run the checks. The devcontainer has the tools.

   ```sh
   task validate && task test
   task build -- all                                        # when the code or the devcontainer changes
   task image:build && task test:container                  # when the image or the start changes
   ```

6. Open a pull request with a title as below. Say what it does, and what you did not test: on a Raspberry Pi, with shutters?

## Names

| What | How | Example |
| --- | --- | --- |
| branch | `<type>/<what>`, lower case, words with `-` | `feat/cc1101-receiver` |
| title of the pull request | [Conventional Commits](https://www.conventionalcommits.org): `<type>(<scope>): <what>`, at most 72 characters; `!` after the type for a change that breaks something | `feat(mqtt): tilt of venetian blinds` |

Types: `feat` (new), `fix`, `docs`, `test`, `ci`, `build`, `refactor`, `perf`, `chore`, `revert`. The scope is optional: a part
(`mqtt`, `web`, `scheduler`, `receiver`, `gpio`, `image`, `devcontainer`). `feature/` works for a branch too, but use
`feat/`. `tests/names.sh <branch> <title>` checks both, and GitHub Actions does the same on every pull request.

## Rules of main

`main` is protected by `.github/rulesets/protect-main.json` (ADR-12):

- only through a pull request, never a direct push, force push or deletion
- one approving review by someone else than who pushed last; a new push asks for a new review, and every comment has to be resolved
- the checks `validate`, `checks` (the binaries, the image and its tests) and `names` pass, on a branch that is up to date with `main`
- squash merge only: the title of the pull request becomes the one signed commit on `main`, and a release ([versions.md](docs/versions.md#release))

Repository admins may merge their own pull request without a review. On GitHub that also skips the checks, so wait until they pass.

`.github/rulesets/protect-release-tags.json` lets only GitHub Actions make a tag `yyyy.m.index`. Nobody can change or move one, or
an old tag `yyyymm.index` or `v*`. Admins can delete a wrong one.

## Keep in mind

- Installations of the Python version switch to this one with the same `operateShutters.conf`: keep the format, the options,
  the REST API and the MQTT topics (ADR-1).
- Never put an `operateShutters.conf` of a real installation in Git, an issue or a log: it has the rolling codes and passwords.
- Every version is pinned. Say what is tested, and what is not.
