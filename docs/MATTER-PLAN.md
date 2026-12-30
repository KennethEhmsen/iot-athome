# WiZ, Matter and Thread — Plan

**Status:** plan only, nothing is built. **Revised:** 2026-12-30. **Decision record:** [ADR-0014](adr/0014-matter-integration-architecture.md). **Starts after:** a real Zigbee bulb works ([runbook](runbooks/zigbee-sonoff.md)).

## In short

- The devices at hand are believed to be WiZ: bulbs, a motion sensor and a remote. The exact models are not confirmed.
- WiZ bulbs speak Matter over Wi-Fi. **They need no Thread and no radio stick.**
- The WiZ motion sensor and remote [do not support Matter](https://faq.wizconnected.com/hc/en/7-wiz-v2/faq/531-do-all-wiz-devices-support-matter/). They talk straight to the bulbs. A Matter controller sees the bulb change, but not why.
- WiZ bulbs also have a local UDP protocol. It works from Windows and says whether the sensor or a remote button caused a change.
- So the order is **WiZ over UDP first** (chosen 2026-12-30), then Matter on a Raspberry Pi, then Thread when there is a Thread device to use it.

| | WiZ over UDP | Matter |
|---|---|---|
| Bulbs: on/off, brightness, colour | Yes | Yes |
| WiZ motion sensor and remote | Yes, through the bulb they are linked to | No |
| Other makers' devices | No | Yes |
| Runs on the Windows PC | Yes | No: [Linux or macOS only, WSL included](https://github.com/matter-js/matterjs-server/blob/main/docs/os_requirements.md) |
| Protocol | Not a published standard, no encryption | Open standard, encrypted |

One bulb should be controlled through one of the two, not both. Otherwise it shows up as two devices.

## Hardware

| Part | Needed for | State |
|---|---|---|
| WiZ bulbs, sensor, remote | Step A | At hand, models to be confirmed |
| Windows PC | Step A | In use |
| Raspberry Pi 4B with a 64-bit OS, always on, preferably on a cable | Steps B to E | At hand. It has the Bluetooth that new devices need for pairing |
| Sonoff ZBDongle-E no. 1 | Zigbee | Ordered |
| Sonoff ZBDongle-E no. 2 | Step E, or a spare for Zigbee | Ordered |

## What every step must fit

These follow the [design of rules, scenes and room light](https://claude.ai/artifact/LMEGtn9774RyrT79bvTc9d) (in Danish), so a rule does not care which protocol a device uses.

| Device says | Entity | Value |
|---|---|---|
| On/off | `switch` | `true` / `false` |
| Level | `brightness` | percent, 1-100 |
| Colour | `color` | `{hue: 0-360, saturation: 0-100}` |
| Motion | `occupancy` | `true` / `false` |
| Light level | `illuminance` | lux |
| Door or window | `contact` | `true` = closed, as in Zigbee2MQTT |
| Temperature | `temperature` | °C |
| Battery | `battery` | percent |
| Button | `action` | `single`, `double`, `hold`, ... |

- State goes on `device.<integration>.<id>.<entity>.state` and commands on `cmd.<integration>.<id>.<entity>`, where `<integration>` is `wiz` or `matter`.
- `action` is an event. A stored button press must not start a rule when state is replayed at startup.
- The combined light command that room light and scenes introduce must be supported here too.
- A new integration also needs its subjects in `COMMANDABLE` (`crates/iot-gateway/src/commands.rs`) and in the gateway's row of `SERVICES` (`crates/iot-cli/src/nats.rs`). The broker drops anything else silently.

## Step A — WiZ over the local network

Runs on the PC, with no Raspberry Pi.

**A1. Try it by hand first.** Use [pywizlight](https://github.com/sbidy/pywizlight) from the command line, then a listener, and write down the answers. They decide how A2 is built:

1. Do the bulbs answer, and do they accept commands? Local control must be on in the WiZ app (*Security*: *Allow local* and *Allow all controls*, [guide](https://www.home-assistant.io/integrations/wiz)). Some newer firmware [only accepts signed commands](https://github.com/sbidy/pywizlight#signed-requests-newer-firmware). The key is in the WiZ app's export for local integration.
2. Does motion arrive as `src: pir`, both when it starts and when it stops?
3. Does each remote button arrive, also when the same button is pressed twice?
4. Can the sensor report without switching the light itself?

**A2. Build it.** The WASM sandbox has no UDP, so this takes the same shape as Zigbee2MQTT:

- `crates/iot-wiz`: a small Rust service. Finds bulbs, sends commands and registers for push messages (UDP 38899 and 38900). Passes JSON to and from MQTT and does no translation.
- `plugins/wiz-adapter`: a WASM plugin that translates to and from the table above. The bulb's MAC address is the device id, because IP addresses change.

**Done when** a WiZ bulb can be controlled from the panel and a rule, motion shows up as `occupancy`, and a remote button starts a rule.

### Known problems with the sensor and remote

- **They need a bulb.** The sensor [broadcasts to nearby lights and never joins the Wi-Fi](https://faq.wizconnected.com/hc/bs/7-wiz-v2/faq/653-what-is-the-pir-motion-sensor-how-does-it-work). If the linked bulb has no power, motion is not seen.
- **Our own commands can hide motion.** After a manual command, which includes one from an integration, the light [ignores the sensor for 15 minutes by default](https://faq.wizconnected.com/hc/lt/7-wiz-v2/faq/655-understanding-the-manual-override/). The delay can be set to 0, which still leaves up to 5 seconds. Motion in that time is probably not reported to us either. Room light would send such commands all the time, so the setting must be changed.
- **Two brains on one lamp.** WiZ switches the light when it sees motion, and so does room light. Room light must read a change with `src: pir` as motion, not as someone touching the lamp. If A1 shows that WiZ cannot be told to leave the lamp alone, the room uses either WiZ's own automation or a Zigbee sensor.
- **Presses can be missed.** The bulb reports the last source, so two presses in a row may look like one.

A Zigbee or Matter motion sensor has none of these limits. For room light a Zigbee mmWave sensor is the better buy: it also sees people who sit still, and it uses the Zigbee path that already exists. With one in the room, the WiZ sensor should be removed from that room in the WiZ app, so only one of them controls the light. Check that Zigbee2MQTT supports the exact model before buying.

## Step B — Matter server on the Raspberry Pi

No IoT-AtHome code. Shows that Matter works in this house.

- `deploy/matter/compose.yml`: [matterjs-server](https://github.com/matter-js/matterjs-server) at a pinned version (1.6.2 is the newest stable at the time of writing), with host networking. Bridge networking does not work.
- `LISTEN_ADDRESS=127.0.0.1`. The API has no login and otherwise answers the whole network.
- A guide in `docs/runbooks/` covering 64-bit OS, IPv6, a fixed address, and the data directory (owner `1000:1000`).
- Back up the data directory. It holds the keys to the house's Matter network, and losing it means pairing every device again.

Pairing a WiZ bulb needs no Bluetooth: it is already on the Wi-Fi, and the WiZ app can open it for another controller ([*Settings*, *Integration*, *Matter*](https://faq.wizconnected.com/hc/en/7-wiz-v2/section/141-matter/)). The server then takes the code with `network_only`. A brand new device needs Bluetooth on the Pi.

**Done when** one bulb is paired and can be switched from the server's own web page, and still can after the Pi restarts. Reach that page through an SSH tunnel.

## Step C — Connect it to the bus

- `crates/iot-matter-link`: a Rust service on the Pi, between the server's WebSocket and Mosquitto on the PC (mTLS, port 8884, own client certificate). Moves messages and does no translation. Replaces the Python script in the old plan.
- `plugins/matter-bridge`: from scaffold to translator, both directions.

| Matter cluster | Entity | Conversion |
|---|---|---|
| OnOff `0x0006` | `switch` | none |
| LevelControl `0x0008` | `brightness` | 1-254 to percent |
| ColorControl `0x0300` | `color` | hue and saturation 0-254, or xy |
| OccupancySensing `0x0406` | `occupancy` | bit 0 |
| IlluminanceMeasurement `0x0400` | `illuminance` | lux = 10^((value - 1) / 10000) |
| BooleanState `0x0045` | `contact` | on contact sensors only; leak sensors use the same cluster |
| TemperatureMeasurement `0x0402` | `temperature` | value / 100 |
| PowerSource `0x002F` | `battery` | half percent |
| Switch `0x003B` | `action` | from events, not attributes |

Details that are easy to miss:

- Buttons arrive as `node_event`, so the topics need an events branch (ADR-0014).
- After a restart or a new pairing, first values come in `node_updated` and not as `attribute_updated`. Handle both, or devices look dead until they change.
- When the link to the server drops, devices must show as unreachable.

**Done when** the server and a simulated device in CI go all the way from rule to command and back, and a real bulb does the same.

The PC must be on for rules to run. Moving the whole system to the Pi solves that, but is a separate decision.

## Step D — Pair from the panel

- `POST /api/v1/matter/commission` takes a QR code or the 11-digit code. Only `admin` may use it, so it comes after the gateway gets roles (step 4 of the rules design).
- A page that scans the code with the camera. Browsers only allow the camera over HTTPS, so on a phone it needs the home-network setup from PR #27.

**Done when** a phone can pair a bulb and see it in the panel within a minute.

## Step E — Thread, only when there is a Thread device

Many battery sensors and some bulbs from other makers use Thread. None of the devices at hand are known to.

The second ZBDongle-E can be the radio. Sonoff [lists OpenThread Border Router as supported](https://dongle.sonoff.tech/guide/zbdongle-e/compatibility/) and offers the firmware.

- **One stick, one job.** Flash one stick with OpenThread RCP and leave the other as Zigbee. Firmware that does both at once exists, but Home Assistant's version of that is deprecated.
- Check that the label says **ZBDongle-E**. ZBDongle-P has a different chip.
- Run [`openthread/border-router`](https://openthread.io/guides/border-router/docker) on the same Pi, with host networking, `NET_ADMIN` and `/dev/net/tun`. `openthread/otbr` is for testing only.
- Speed 460800 and no hardware flow control, for example `spinel+hdlc+uart:///dev/serial/by-id/<stick>?uart-baudrate=460800`. Wrong flow control is the most common mistake in [user reports](https://community.home-assistant.io/t/modern-guide-to-thread-on-a-sonoff-zigbee-3-0-usb-dongle-plus-v2/921089). A few users there report a stick that stopped working later.
- Keep the Zigbee firmware file, so the stick can be flashed back.
- Give the Matter server the Thread network's credentials before pairing.
- On the Pi 4B, use a USB 2 port (black). USB 3 disturbs 2.4 GHz.
- Put the sticks on extension cables, apart from each other, and choose a Thread channel away from Zigbee's.

A Thread border router already in the house, such as some Google, Apple or Amazon speakers, may make the stick unnecessary.

**Done when** a Thread device is paired and still answers after the Pi restarts.

## Risks

| Risk | What we do |
|---|---|
| WiZ removes or locks local control in a firmware update | Matter is the fallback for the bulbs. Keep `iot-wiz` small |
| Anyone on the Wi-Fi can control or imitate WiZ devices | As for 433 MHz: they may switch lights, but never control locks or an alarm alone |
| The WiZ signing key leaks | Lives only in local configuration, never in the repository or in logs |
| The router blocks multicast or IPv6, so Matter devices disappear | Step B finds this before any code is written |
| A Matter server update breaks something | Pinned version, updated on purpose, tested in CI |
| The Pi's SD card fails | Backup from step B |

## Not included

- Showing our devices to Apple Home, Google Home or Alexa. It needs a decision of its own.
- Matter locks, blinds, thermostats and cameras.
- White tone (colour temperature), until the rest of the system supports it.

## Open questions

1. Which models are the bulbs, sensor and remote? The label and the WiZ app show it. Only WiZ lights and plugs made after Q2 2021 support Matter.
2. Is there already a Thread border router in the house?
