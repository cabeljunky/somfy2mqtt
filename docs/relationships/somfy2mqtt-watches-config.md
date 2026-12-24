---
architecture: ../calm/somfy2mqtt.architecture.json
url-to-local-file-mapping: ../calm/url-mapping.json
relationship-id: somfy2mqtt-watches-config
id: "somfy2mqtt-watches-config"
title: "Somfy2mqtt Watches Config"
---

# Somfy2mqtt Watches Config

## Details
<div class="table-container">
    <table>
        <tbody>
        <tr>
            <th>Unique Id</th>
            <td>somfy2mqtt-watches-config</td>
        </tr>
        <tr>
            <th>Description</th>
            <td>Looks at the file every 5 seconds; a change by someone else that loads reloads the service, its own writes never do (ADR-27).</td>
        </tr>
        </tbody>
    </table>
</div>

## Related Nodes
<p align="center">
  <img src="_diagrams/somfy2mqtt-watches-config-1.svg" alt="Diagram 1" />
</p>

## Controls
_No controls defined._

## Metadata
<p class="empty-message">No metadata defined.</p>
