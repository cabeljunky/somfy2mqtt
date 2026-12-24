---
architecture: ../calm/somfy2mqtt.architecture.json
url-to-local-file-mapping: ../calm/url-mapping.json
node-id: mqtt-client
id: "mqtt-client"
title: "MQTT client"
---

# MQTT client

## Details
<div class="table-container">
    <table>
        <tbody>
        <tr>
            <th>Unique Id</th>
            <td>mqtt-client</td>
        </tr>
        <tr>
            <th>Name</th>
            <td>MQTT client</td>
        </tr>
        <tr>
            <th>Description</th>
            <td>Commands from MQTT, positions to MQTT, Home Assistant discovery.</td>
        </tr>
        <tr>
            <th>Node Type</th>
            <td>component</td>
        </tr>
        </tbody>
    </table>
</div>

## Interfaces
<p class="empty-message">No interfaces defined.</p>

## Related Nodes
<p align="center">
  <img src="_diagrams/mqtt-client-1.svg" alt="Diagram 1" />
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
            <td>src/mqtt.rs</td>
        </tr>
        </tbody>
    </table>
</div>
