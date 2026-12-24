---
architecture: ../calm/somfy2mqtt.architecture.json
url-to-local-file-mapping: ../calm/url-mapping.json
relationship-id: mqtt-client-to-broker
id: "mqtt-client-to-broker"
title: "Mqtt Client To Broker"
---

# Mqtt Client To Broker

## Details
<div class="table-container">
    <table>
        <tbody>
        <tr>
            <th>Unique Id</th>
            <td>mqtt-client-to-broker</td>
        </tr>
        <tr>
            <th>Description</th>
            <td>Subscribes to the commands and homeassistant/status, publishes the positions, availability and discovery (ADR-28).</td>
        </tr>
        <tr>
            <th>Protocol</th>
            <td>TCP</td>
        </tr>
        </tbody>
    </table>
</div>

## Related Nodes
<p align="center">
  <img src="_diagrams/mqtt-client-to-broker-1.svg" alt="Diagram 1" />
</p>

## Controls
_No controls defined._

## Metadata
<p class="empty-message">No metadata defined.</p>
