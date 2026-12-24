---
architecture: ../calm/somfy2mqtt.architecture.json
url-to-local-file-mapping: ../calm/url-mapping.json
id: application-flow
title: Application flow
---

# Application flow

What happens inside the service. CALM describes the parts and not the steps inside them, so this page is kept by hand in
`docs/tooling/templates/uml/application-flow.md`. The [flows](../index.md#flows) show how the parts work together.

## somfy2mqtt -auto -mqtt

<p align="center">
  <img src="_diagrams/application-flow-1.svg" alt="Diagram 1" />
</p>

## A command for a shutter

<p align="center">
  <img src="_diagrams/application-flow-2.svg" alt="Diagram 2" />
</p>
