---
architecture: ../calm/somfy2mqtt.architecture.json
url-to-local-file-mapping: ../calm/url-mapping.json
node-id: orchestrator
id: "orchestrator"
title: "Docker, or Kubernetes with Helm"
---

# Docker, or Kubernetes with Helm

## Details
<div class="table-container">
    <table>
        <tbody>
        <tr>
            <th>Unique Id</th>
            <td>orchestrator</td>
        </tr>
        <tr>
            <th>Name</th>
            <td>Docker, or Kubernetes with Helm</td>
        </tr>
        <tr>
            <th>Description</th>
            <td>Runs the container image (compose, or the Helm chart on Kubernetes), and restarts it when it is not live.</td>
        </tr>
        <tr>
            <th>Node Type</th>
            <td>system</td>
        </tr>
        </tbody>
    </table>
</div>

## Interfaces
<p class="empty-message">No interfaces defined.</p>

## Related Nodes
<p align="center">
  <img src="_diagrams/orchestrator-1.svg" alt="Diagram 1" />
</p>

## Controls
_No controls defined._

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
            <th>Source</th>
            <td>compose.yaml, charts/somfy2mqtt/</td>
        </tr>
        </tbody>
    </table>
</div>
