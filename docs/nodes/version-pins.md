---
architecture: ../calm/somfy2mqtt.architecture.json
url-to-local-file-mapping: ../calm/url-mapping.json
node-id: version-pins
id: "version-pins"
title: "Pinned versions"
---

# Pinned versions

## Details
<div class="table-container">
    <table>
        <tbody>
        <tr>
            <th>Unique Id</th>
            <td>version-pins</td>
        </tr>
        <tr>
            <th>Name</th>
            <td>Pinned versions</td>
        </tr>
        <tr>
            <th>Description</th>
            <td>Rust, the base images (Alpine), QEMU for the arm/v7 test, and the tools.</td>
        </tr>
        <tr>
            <th>Node Type</th>
            <td>data-asset</td>
        </tr>
        </tbody>
    </table>
</div>

## Interfaces
<p class="empty-message">No interfaces defined.</p>

## Related Nodes
<p align="center">
  <img src="_diagrams/version-pins-1.svg" alt="Diagram 1" />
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
            <td>rust-toolchain.toml, versions.env, scripts/tools.txt</td>
        </tr>
        </tbody>
    </table>
</div>
