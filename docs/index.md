---
architecture: calm/somfy2mqtt.architecture.json
url-to-local-file-mapping: calm/url-mapping.json
id: index
title: Welcome to CALM Documentation
sidebar_position: 1
slug: /
---

# Welcome to CALM Documentation

This documentation is generated from the **CALM Architecture-as-Code** model.

## High Level Architecture
<p align="center">
  <img src="_diagrams/index-1.svg" alt="Diagram 1" />
</p>

## Nodes
- [Resident](nodes/resident.md)
- [Maintainer](nodes/maintainer.md)
- [somfy2mqtt](nodes/somfy2mqtt.md)
- [Command line](nodes/cli.md)
- [Web server](nodes/web-server.md)
- [MQTT client](nodes/mqtt-client.md)
- [Scheduler](nodes/scheduler.md)
- [Receiver](nodes/receiver.md)
- [Shutters](nodes/shutter-model.md)
- [Transmitter](nodes/rf-transmitter.md)
- [Health](nodes/health.md)
- [Telemetry](nodes/telemetry.md)
- [operateShutters.conf](nodes/config-file.md)
- [GPIO](nodes/gpio.md)
- [Somfy RTS shutters](nodes/shutters.md)
- [Somfy remotes](nodes/remotes.md)
- [Home Assistant](nodes/home-assistant.md)
- [MQTT broker](nodes/mqtt-broker.md)
- [OpenTelemetry Collector](nodes/otel-collector.md)
- [OpenBao](nodes/openbao.md)
- [Docker, or Kubernetes with Helm](nodes/orchestrator.md)
- [Build system](nodes/build-system.md)
- [Scripts](nodes/scripts.md)
- [Checks and tests](nodes/checks.md)
- [Devcontainer](nodes/devcontainer.md)
- [Pinned versions](nodes/version-pins.md)
- [Binaries](nodes/binaries.md)
- [Container image](nodes/container-image.md)
- [GitHub Actions](nodes/github-actions.md)
- [Registry](nodes/registry.md)
- [GitHub releases](nodes/github-releases.md)
- [GitHub repository](nodes/github-repository.md)
- [Sigstore](nodes/sigstore.md)

## Relationships
- [System Parts](relationships/system-parts.md)
- [Build System Parts](relationships/build-system-parts.md)
- [Orchestrator Runs Image](relationships/orchestrator-runs-image.md)
- [Resident Uses Web](relationships/resident-uses-web.md)
- [Resident Uses Ha](relationships/resident-uses-ha.md)
- [Resident Uses Cli](relationships/resident-uses-cli.md)
- [Resident Presses Remote](relationships/resident-presses-remote.md)
- [Maintainer Builds](relationships/maintainer-builds.md)
- [Maintainer Checks](relationships/maintainer-checks.md)
- [Maintainer Merges](relationships/maintainer-merges.md)
- [Web To Shutter](relationships/web-to-shutter.md)
- [Cli To Shutter](relationships/cli-to-shutter.md)
- [Mqtt To Shutter](relationships/mqtt-to-shutter.md)
- [Scheduler To Shutter](relationships/scheduler-to-shutter.md)
- [Receiver To Shutter](relationships/receiver-to-shutter.md)
- [Shutter Uses Config](relationships/shutter-uses-config.md)
- [Shutter To Rf](relationships/shutter-to-rf.md)
- [Rf To Gpio](relationships/rf-to-gpio.md)
- [Gpio To Shutters](relationships/gpio-to-shutters.md)
- [Remotes To Receiver](relationships/remotes-to-receiver.md)
- [Ha To Broker](relationships/ha-to-broker.md)
- [Mqtt Client To Broker](relationships/mqtt-client-to-broker.md)
- [Orchestrator Probes](relationships/orchestrator-probes.md)
- [Web Asks Health](relationships/web-asks-health.md)
- [Telemetry To Collector](relationships/telemetry-to-collector.md)
- [Orchestrator Pulls Image](relationships/orchestrator-pulls-image.md)
- [Scripts Use Devcontainer](relationships/scripts-use-devcontainer.md)
- [Devcontainer Makes Binaries](relationships/devcontainer-makes-binaries.md)
- [Scripts Build Image](relationships/scripts-build-image.md)
- [Checks Read Pins](relationships/checks-read-pins.md)
- [Actions Run Checks](relationships/actions-run-checks.md)
- [Actions Use Devcontainer](relationships/actions-use-devcontainer.md)
- [Actions Test Image](relationships/actions-test-image.md)
- [Actions Push Image](relationships/actions-push-image.md)
- [Actions Release](relationships/actions-release.md)
- [Orchestrator Reads Openbao](relationships/orchestrator-reads-openbao.md)
- [Build System Applies Rulesets](relationships/build-system-applies-rulesets.md)
- [Actions Sign Vex](relationships/actions-sign-vex.md)
- [Somfy2mqtt Watches Config](relationships/somfy2mqtt-watches-config.md)
- [Orchestrator Reads Log](relationships/orchestrator-reads-log.md)

## Flows
- [Move a shutter from the web UI](flows/flow-web-command.md)
- [Move a shutter from Home Assistant](flows/flow-home-assistant.md)
- [A press on a physical remote](flows/flow-remote.md)
- [A schedule at sunset](flows/flow-schedule.md)
- [Run it in a container](flows/flow-probes.md)
- [Build it for the Raspberry Pi](flows/flow-build.md)
- [A merge is a release](flows/flow-release.md)

## Metadata
<div class="table-container">
    <table>
        <thead>
        <tr>
            <th>Key</th>
            <th>Value</th>
        </tr>
        </thead>
        <tbody>
        <tr>
            <th>Version</th>
            <td>1.0.0</td>
        </tr>
        <tr>
            <th>Calm Version</th>
            <td>1.0</td>
        </tr>
        <tr>
            <th>Use Cases</th>
            <td>docs/use-cases.md</td>
        </tr>
        <tr>
            <th>Decisions</th>
            <td>docs/decisions.md</td>
        </tr>
        </tbody>
    </table>
</div>

## ADRs
- [decisions.md](decisions.md)
