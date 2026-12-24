---
architecture: ../calm/somfy2mqtt.architecture.json
url-to-local-file-mapping: ../calm/url-mapping.json
node-id: github-actions
id: "github-actions"
title: "GitHub Actions"
---

# GitHub Actions

## Details
<div class="table-container">
    <table>
        <tbody>
        <tr>
            <th>Unique Id</th>
            <td>github-actions</td>
        </tr>
        <tr>
            <th>Name</th>
            <td>GitHub Actions</td>
        </tr>
        <tr>
            <th>Description</th>
            <td>Checks every pull request, builds and tests, releases every merge, and publishes the images of every release.</td>
        </tr>
        <tr>
            <th>Node Type</th>
            <td>service</td>
        </tr>
        </tbody>
    </table>
</div>

## Interfaces
<p class="empty-message">No interfaces defined.</p>

## Related Nodes
<p align="center">
  <img src="_diagrams/github-actions-1.svg" alt="Diagram 1" />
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
            <td>.github/workflows/</td>
        </tr>
        </tbody>
    </table>
</div>
