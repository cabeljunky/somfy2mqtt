# Architecture

How somfy2mqtt is made up, and how it is used and built. The model is in [FINOS CALM](https://calm.finos.org) (Common
Architecture Language Model, 1.0): one JSON file, [somfy2mqtt.architecture.json](calm/somfy2mqtt.architecture.json), from which a
program makes all pages and diagrams.

Start at [index.md](index.md), which has a page for every part, connection and flow. The [use cases](use-cases.md) say
what it has to do, and the [decisions](decisions.md) why it is like this.

![Architecture](_diagrams/index-1.svg)

## Flows

How it is used, step by step.

| Flow | What happens | Use cases | Decisions |
| --- | --- | --- | --- |
| [Move a shutter from the web UI](flows/flow-web-command.md) | The same for the REST API and the command line. | UC-1, UC-6 | ADR-1, ADR-2, ADR-15 |
| [Move a shutter from Home Assistant](flows/flow-home-assistant.md) | Over MQTT, with discovery. | UC-2 | ADR-1 |
| [A press on a physical remote](flows/flow-remote.md) | The shutter moves by itself; somfy2mqtt follows. | UC-5 | ADR-2, ADR-15 |
| [A schedule at sunset](flows/flow-schedule.md) | The scheduler plans the events of the day. | UC-4 | ADR-1 |
| [Run it in a container](flows/flow-probes.md) | Started, live, ready; restarted only when it hangs. | UC-8, UC-9, UC-17, UC-18, UC-19, UC-20 | ADR-3, ADR-4, ADR-5, ADR-16, ADR-17, ADR-18, ADR-20 |
| [Build it for the Raspberry Pi](flows/flow-build.md) | Only Docker on the computer. | UC-10, UC-12 | ADR-7, ADR-8, ADR-9 |
| [A merge is a release](flows/flow-release.md) | Only reviewed and tested code. | UC-15, UC-16, UC-17, UC-20 | ADR-12, ADR-13, ADR-14, ADR-16, ADR-20 |

### Move a shutter from the web UI

![Move a shutter from the web UI](flows/_diagrams/flow-web-command-1.svg)

### Move a shutter from Home Assistant

![Move a shutter from Home Assistant](flows/_diagrams/flow-home-assistant-1.svg)

### A press on a physical remote

![A press on a physical remote](flows/_diagrams/flow-remote-1.svg)

### A schedule at sunset

![A schedule at sunset](flows/_diagrams/flow-schedule-1.svg)

### Run it in a container

![Run it in a container](flows/_diagrams/flow-probes-1.svg)

### Build it for the Raspberry Pi

![Build it for the Raspberry Pi](flows/_diagrams/flow-build-1.svg)

### A merge is a release

![A merge is a release](flows/_diagrams/flow-release-1.svg)

## Application flow

What happens inside the service, with the choices that are made. See [the page](uml/application-flow.md).

### somfy2mqtt -auto -mqtt

![somfy2mqtt -auto -mqtt](uml/_diagrams/application-flow-1.svg)

### A command for a shutter

![A command for a shutter](uml/_diagrams/application-flow-2.svg)

## Controls

What keeps it safe. The model has the settings of each control, and [calm/controls](calm/controls) what they have to look like.

| Control | What it does | Decision |
| --- | --- | --- |
| `pinned-versions` | Rust, the base images, the tools and the crates have a fixed version; images by digest, downloads by checksum. | ADR-8 |
| `no-private-data` | operateShutters.conf has the rolling codes and the MQTT password: it is never in Git or in a build context. | ADR-3 |
| `own-mirror` | Every base image and the tools can come from our own registry and mirror. | ADR-6 |
| `tested-images` | GitHub Actions starts the image on amd64 and arm64, checks the probes and stops it, before it is published. | ADR-4 |
| `small-image` | The image has no shell, package manager, libc, compiler or C daemon: only the static binary; it runs as nonroot. | ADR-20 |
| `network-policy` | On Kubernetes the pod is only reached on its web port, and only reaches DNS, the MQTT broker, the OTLP collector and pigpiod. | ADR-18 |

## Change it

Never change a generated page. Change the source, and make the pages again:

```sh
task calm:validate   # check the model
task calm:docs       # check it, and make the pages and diagrams; seconds, the first time a minute
task hooks           # once: do that by itself when a commit changes the model
```

You need Docker and Python 3. The first time, it downloads the CALM CLI and a browser that draws the diagrams. `task
test:unit` fails when the pages are older than the model, and needs no Docker for that.

| In `docs/` | What it is | |
| --- | --- | --- |
| [calm/](calm) | the model, and a file per control | source |
| [tooling/templates/uml/](tooling/templates/uml) | the application flow, in Mermaid: CALM cannot describe that | source |
| `architecture.md` | this page; a check compares its flows and controls with the model | source |
| [tooling/](tooling) | the scripts, the same as in the other repositories of the platform | source |
| [index.md](index.md), `nodes/`, `relationships/`, `flows/`, `uml/`, `_diagrams/` | a page with its diagram for everything in the model | generated |
