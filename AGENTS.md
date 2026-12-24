# AGENTS.md

somfy2mqtt: Somfy RTS shutters on a Raspberry Pi, from the web UI, MQTT / Home Assistant (and through it Amazon Echo), a schedule and the
command line. A Rust port of the Python Pi-Somfy. README.md has the layout, docs/ the details.

## Start with the use cases and the decisions

[docs/use-cases.md](docs/use-cases.md) has what the project has to do, [docs/decisions.md](docs/decisions.md) why it is built this
way (ADRs). They are the base of every design and every change:

1. Before you design or build something, read the use cases that it touches and the ADRs that they name.
2. No use case for it yet? Add one first (`UC-n`): the requirement, how to use it, the ADRs, the tests, and what is not tested.
3. Stay within the ADRs. When a change needs another choice, tell the user and, when they agree, add a new ADR and mark the old
   one "Replaced by ADR-n". Never work around one silently. A new choice between real options is also a new ADR.
4. Write the test that proves the use case, name it there, and run it. `task test:unit` fails when a use
   case has no test or names one that does not exist.
5. Does a part, a connection or a flow change? Change the CALM model in `docs/calm` too, and run `docs/tooling/generate.sh`.
   Never edit the pages that it makes ([docs/architecture.md](docs/architecture.md)).

## Commands

```sh
task validate                          # all checks of the files, also cargo fmt and clippy; -- <check> for one
task test                              # the Rust tests, and the scripts with fakes
task build -- [pi|host|all]            # the binaries, in the devcontainer: build/somfy2mqtt-<target>
task image:build && task test:container  # the container image: structure, probes, graceful stop
tests/names.sh <branch> <title>        # naming of branches and pull requests: CONTRIBUTING.md
```

## Rules

- An AI agent works on a branch and opens a pull request. It never merges.
- Run `task validate` and `task test` after every change, and `task test:container` when the image or the start changes.
- `main` only takes reviewed pull requests, and every merge is a release (ADR-12, ADR-13). Branches and titles follow
  CONTRIBUTING.md#names. A new job in the build workflow goes in the `needs` of its job `checks`.
- It replaces the Python version (ADR-1): keep the command-line options, `operateShutters.conf`, the REST API and the MQTT
  topics the same. A change there breaks installations and the Home Assistant component.
- The rolling code in `operateShutters.conf` is the pairing with the shutters: never lose it, never send the same one twice.
- Pin every version and checksum. No secrets in Git, in a container image or in a log: `operateShutters.conf` has the MQTT password.
- Scripts run on macOS and Linux: no GNU-only options, and nothing newer than Bash 3.2.
- Say what is tested. The tests have no Raspberry Pi, no radio and no shutters.
- Keep it simple: short scripts, plain English in the docs. Update the docs in the same change.
