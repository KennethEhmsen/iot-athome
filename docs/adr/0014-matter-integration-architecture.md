# ADR-0014: Matter / Thread Integration Architecture

- **Status:** Accepted
- **Date:** 2026-04-26, revised 2026-12-30 before anything but the plugin scaffold was built
- **Anchors:** [ADR-0003](0003-plugin-abi-wasm-component-model.md), [ADR-0013](0013-zigbee2mqtt-wasm-migration.md), [docs/MATTER-PLAN.md](../MATTER-PLAN.md)

## What the revision changes

| | April 2026 | Now |
|---|---|---|
| Controller | `python-matter-server` | `matterjs-server` |
| Link to MQTT | ~50-line Python script | Small Rust service |
| Runs on | The hub, any OS | A 64-bit Linux machine, separate from a Windows PC |
| Topics | Attributes and commands | Also events, availability and device structure |
| Thread radio | nRF52840 or SkyConnect | Sonoff ZBDongle-E, and only when a Thread device needs it |

The first version argued for the Python server on its track record. That server [has ended](https://github.com/matter-js/python-matter-server): 8.1.2 is its last version, and its README points to matterjs-server. The old text is in git history.

## Context

Matter is the Connectivity Standards Alliance's IP-based smart-home protocol. It runs over Wi-Fi, Ethernet or Thread, a low-power IPv6 mesh. This ADR covers IoT-AtHome as a **controller**: it pairs and controls Matter devices. Acting as a **bridge**, which shows our devices to Apple Home, Google Home or Alexa, needs its own ADR.

A WASM plugin cannot speak Matter itself. The sandbox has no UDP, multicast or Bluetooth, and pairing depends on timing that does not fit fuel-metered calls. So Matter follows Zigbee2MQTT's pattern: an external process speaks the protocol, and a plugin translates.

## Decision

```text
Matter device ─ Wi-Fi/Thread ─ matterjs-server ─ WebSocket ─ iot-matter-link ─ MQTT ─ matter-bridge ─ NATS
                               └────────── Linux machine ─────────┘                   └ plugin host ┘
```

### Controller: `matterjs-server`

[matterjs-server](https://github.com/matter-js/matterjs-server) is the Open Home Foundation's replacement for the Python server and keeps its WebSocket API. It is the server behind Home Assistant's Matter support, and [certified by the CSA](https://github.com/matter-js/matterjs-server/blob/main/CERTIFICATIONS.md) as a software component. We run a pinned version of the official container image.

### It runs on Linux

The server [supports only 64-bit Linux and macOS](https://github.com/matter-js/matterjs-server/blob/main/docs/os_requirements.md), and rules out WSL. Its container needs host networking. On a Windows PC, Matter therefore needs a second machine on the same network, such as a Raspberry Pi. The rest of the system can stay where it is.

### Link: a Rust service

`iot-matter-link` runs next to the server and moves messages between its WebSocket and Mosquitto. It is Rust and not Python because the job grew: it must reconnect, fetch all state again, match replies to commands and report lost connections. Rust also avoids a new runtime and reuses the workspace's TLS code. It holds no knowledge of clusters. Translation stays in the sandboxed plugin.

```text
matter/nodes/<node>/endpoints/<endpoint>/clusters/<cluster>/<attribute>     state
matter/nodes/<node>/endpoints/<endpoint>/events/<cluster>/<event>           events such as button presses, never retained
matter/nodes/<node>/info                                                    availability and device types
matter/cmd/<node>/endpoints/<endpoint>/clusters/<cluster>/<command>         command
matter/cmd/<node>/endpoints/<endpoint>/clusters/<cluster>/<command>/reply   result
```

The scaffold's filter, `matter/nodes/+/+/+/+/+`, has five levels after `nodes`. The state topic has six, so the filter matches nothing. It must be corrected when the plugin is built.

### Plugin: `matter-bridge`

Publishes on `device.matter.<node>-<endpoint>.<entity>.state` and takes commands on `cmd.matter.<node>-<endpoint>.<entity>`. Entity names and units are the ones Zigbee uses, so rules, scenes and room light work the same for both. The mapping is in the [plan](../MATTER-PLAN.md).

### Thread is optional

Matter over Wi-Fi needs no Thread. When a Thread device arrives, `openthread/border-router` runs on the same Linux machine with a Sonoff ZBDongle-E flashed with OpenThread RCP firmware. That stick does Thread only, and Zigbee keeps a stick of its own.

### WiZ devices use another path

WiZ bulbs support Matter, but the WiZ motion sensor and remote do not. The bulbs' local UDP protocol carries both, and it works from Windows. The plan therefore adds a separate WiZ integration and does it first. It has the same shape as this one and gets its own ADR when it is built.

## Security

- The server's WebSocket API has no login and by default answers on every interface. It listens on 127.0.0.1 only. The link is its only client.
- The link reaches Mosquitto over mTLS with its own certificate, limited to `matter/#`. This requires the strict ACL from `iotctl mosquitto regen-acl`. The dev ACL still allows everything.
- The server's data directory holds the Matter network's keys. It is backed up and treated as a secret.
- Pairing a device is an `admin` action.

## Consequences

**Positive**

- Plugins need no new capability, and translation stays sandboxed.
- Others keep up with the Matter specification.
- Installations without Matter are not affected.

**Negative**

- Windows users need another machine for Matter.
- Three parts to run (server, link, plugin) against Zigbee's two.
- Matter depends on working IPv6 and multicast in the home network, which some routers break.
- Checking a new device's certificate and updating firmware work best with internet access. Control does not need it.

## Alternatives considered

- **Stay on `python-matter-server`.** Works today, but gets no more fixes.
- **Use the matter.js library directly.** More control, but we would rebuild what the server already does.
- **The C++ SDK or `chip-tool`.** Heavy to build, and `chip-tool` starts a process per command and gives no steady stream of events.
- **Home Assistant as the Matter hub.** Best tested, but a second smart home system with its own devices and rules.
- **Run the server in WSL or Docker Desktop on Windows.** Not supported by the server.
- **Connect the link directly to NATS.** One hop fewer, but translation would leave the sandbox.
- **Google's or Apple's API as the controller.** Depends on their cloud, against the local-first goal.

## Supersession trigger

- The plugin host gets a WebSocket capability, so the link can go away.
- A Rust Matter controller reaches the same level as matter.js.
