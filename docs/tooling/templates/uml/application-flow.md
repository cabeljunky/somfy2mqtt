---
id: application-flow
title: Application flow
---

# Application flow

What happens inside the service. CALM describes the parts and not the steps inside them, so this page is kept by hand in
`docs/tooling/templates/uml/application-flow.md`. The [flows](../index.md#flows) show how the parts work together.

## somfy2mqtt -auto -mqtt

```mermaid
---
config:
  handDrawnSeed: 1
---
flowchart TB
  a(["somfy2mqtt -auto -mqtt"]) --> b{"Is operateShutters.conf valid?"}
  b -->|no| x(["Stop with a message"])
  b -->|yes| c{"GPIO"}
  c -->|"any Pi (default)"| e["Open the /dev/gpiochip of the header"]
  c -->|SOMFY_GPIO=pigpio| d["Connect to pigpiod, start it when needed"]
  c -->|GPIOHost| f["Connect to pigpiod or rgpiod on that Pi"]
  c -->|none| g["Log the commands, send nothing"]
  d & e & f & g --> h["Start the scheduler, MQTT and the receiver"]
  h --> i["Bind the web server: /startupz is 200"]
  i --> j{"MQTT broker connected?"}
  j -->|no| k["/readyz is 503, try again"] --> j
  j -->|yes| l(["/readyz is 200"])
```

## A command for a shutter

```mermaid
---
config:
  handDrawnSeed: 1
---
flowchart TB
  a(["up, down, stop or a position"]) --> b{"Is the shutter known?"}
  b -->|no| x(["An error, nothing is sent"])
  b -->|yes| c["Take the lock of the shutter"]
  c --> d["Write the next rolling code to operateShutters.conf"]
  d --> e{"Written?"}
  e -->|no| x
  e -->|yes| f["Send the frame, repeated for a long press"]
  f --> g["Follow the position with the travel time"]
  g --> h(["Save the position, publish it to MQTT"])
```
