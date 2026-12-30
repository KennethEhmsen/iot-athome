# IoT-AtHome — Project Status

**As of:** 2026-12-30. Latest tag: `v0.6.0-m5b`. Current milestone: M6 (hardening, [plan](M6-PLAN.md)).

A snapshot, not a source of truth: the code, the ADRs and the milestone plans win. Earlier versions of this file, with the per-milestone details, are in git history and in `Mn-RETROSPECTIVE.md`.

## What works

| Area | State |
|---|---|
| Dev stack | NATS, Mosquitto and Envoy start and are tested. NATS did not start between M5a and December 2026 ([ADR-0016](adr/0016-nats-service-credentials.md)). |
| Bus security | mTLS plus a 90-day JWT per service and per plugin, each limited to its own subjects. Creds are renewed automatically. |
| Login | The panel and the gateway's API require a sign-in through Keycloak ([ADR-0017](adr/0017-panel-login.md)). Everyone who can sign in can do everything. |
| Phones and tablets | HTTPS on the home network, off until `tools/lan.sh` turns it on ([guide](runbooks/phone-access.md)). Tested with an emulated phone browser, not yet with a real phone. |
| Device state | A plugin publishes state, the registry registers the device, and the gateway streams it to the panel. The last known state survives a panel reload. |
| Device control | On, off and toggle for Zigbee, from a rule, `iot-voice send` or the panel's switch (on/off) to `zigbee2mqtt/<name>/set`. Brightness and colour from a rule or the panel's sliders. **Tested with a simulated bulb, not yet with a real one.** |
| Rules | YAML with CEL conditions, triggered by device state, durations ("no motion for 5 minutes"), clock times, the sun or voice intents. Timers survive a restart, edits take effect at once, and `iotctl rule trace` tells why a rule did or did not run. **Tested with simulated devices, not yet with real ones.** |
| Rooms | Made in the panel, with their devices and automatic light: on when someone comes into a dark room, dimmed and then off when it is empty, and left alone when a person has used the switch ([ADR-0020](adr/0020-rooms-and-room-light.md)). **Tested with a simulated sensor and bulb, not yet with real ones.** |
| Scenes and house mode | Saved in the panel from how the lamps are, started from the panel, by voice or by a rule, and undone with one tap. The house is home, away or night, and rules can use it ([ADR-0021](adr/0021-scenes-and-house-mode.md)). **Tested with simulated bulbs, not yet with real ones.** |
| Rules in the panel | Make, test, change and delete rules as a form or as YAML, turn them on and off, and see why each did or did not run. Only administrators can change rules, rooms and scenes ([ADR-0022](adr/0022-rules-in-the-panel.md)). |
| Plugins | WASM components with per-manifest limits on bus, MQTT, HTTP and CPU. The host can wake a plugin on a timer and hand it settings. Restarted on crash, parked after repeated crashes. |
| Voice | Text intents work. Microphone, Whisper and wake phrase are behind build features. |
| History | Optional TimescaleDB backend with a chart in the panel. |

## Plugins

| Plugin | State |
|---|---|
| `zigbee2mqtt-adapter` | Reads and controls (on/off/toggle, brightness, colour) |
| `sdr433-adapter` | Reads 433 MHz sensors through rtl_433, also door, leak and smoke sensors that only send a code ([setup](../plugins/sdr433-adapter/README.md)). Not yet tested with real sensors. |
| `weather-poller` | Publishes current weather from Open-Meteo every 10 minutes ([setup](../plugins/weather-poller/README.md)) |
| `matter-bridge` | Scaffold: logs messages, translates nothing ([plan](MATTER-PLAN.md)) |
| `power-meter-3ph` | Manifest only |
| `demo-echo` | Example |

## Known gaps

- Commands from the panel are in the gateway's log, but not in the audit log.
- The gateway only tells administrators from everyone else, so a guest account can still switch lamps and start scenes.
- Keycloak and the panel answer on the PC they run on only. Phones and tablets need HTTPS and a name the whole network knows.
- No white tone (colour temperature).
- A Zigbee device with capital letters in its name can be controlled only after it has reported once.
- Mosquitto's ACL in the dev stack still lets every client use every topic. `iotctl mosquitto regen-acl` can generate a strict one.
- There is no packaging for a permanent installation. `tools/run-dev.sh` is a developer loop.

## Next

1. Test with a real bulb: [runbook](runbooks/zigbee-sonoff.md).
2. WiZ bulbs, then Matter on a Raspberry Pi: [plan](MATTER-PLAN.md).
3. The external penetration test in M6, once control works on real hardware.
