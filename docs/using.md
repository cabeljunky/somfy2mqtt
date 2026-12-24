# Using it

```sh
somfy2mqtt -c operateShutters.conf -auto -mqtt         # scheduler + web UI + MQTT
somfy2mqtt -c operateShutters.conf Living -up          # one-shot commands
somfy2mqtt -c operateShutters.conf Living -press up down -long
somfy2mqtt -c operateShutters.conf Living -dd 15 -30   # dusk/dawn with delays (minutes)
somfy2mqtt -h
```

The config file defaults to `$CONFIG`, then `./operateShutters.conf`; a missing one is created from `defaultConfig.conf`.
`start.sh` and `installService.sh` (systemd) work like the original scripts.

| Part | Start with | Settings |
| --- | --- | --- |
| web UI and REST API (`/cmd/...`) | `-auto` | `HTTPPort`, `Password` |
| scheduler, sunrise and sunset | `-auto` | the schedule in the web UI, `Latitude`, `Longitude` |
| MQTT and Home Assistant discovery | `-mqtt` | `[MQTT]` |
| physical remotes | `-auto` | `RXGPIO`, a 433.42 MHz receiver |

`-echo` of the Python version is accepted and does nothing (ADR-19).

The Home Assistant custom component of the original project talks to the same `/cmd/...` API and stays in Python (not here).
