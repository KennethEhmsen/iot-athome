# Runbook: a real Zigbee bulb on the dev stack

From a Sonoff ZBDongle-E in a USB port to `iot-voice send "turn on the kitchen light"` switching a bulb. Written for Windows with Git Bash; on Linux only the serial port and the driver step differ.

The software path is tested with a simulated bulb. The steps that need the stick are not yet tested on real hardware.

```
iot-voice ─NATS─► iot-automation ─NATS─► iot-plugin-host (zigbee2mqtt-adapter)
                                              │ MQTT
                              Mosquitto ◄─────┘
                                  │ MQTT
                             Zigbee2MQTT ─USB─► ZBDongle-E ─radio─► bulb
```

## Before the stick arrives

You need Docker, Rust, and Node.js 24 (Zigbee2MQTT accepts 22.2 or newer).

1. Mint certificates and NATS creds, and start the stack:

   ```bash
   ./tools/devcerts/mint.sh
   docker compose -f deploy/compose/dev-stack.yml up -d
   cargo run -p iot-cli --bin iotctl -- ping      # must print "pong"
   ```

2. Build the services and the Zigbee plugin:

   ```bash
   cargo build --release
   (cd plugins/zigbee2mqtt-adapter && cargo build --release)
   cp plugins/zigbee2mqtt-adapter/target/wasm32-wasip2/release/zigbee2mqtt_adapter.wasm \
      plugins/zigbee2mqtt-adapter/plugin.wasm
   ```

3. Install the plugin and the example rule:

   ```bash
   ./target/release/iotctl plugin install plugins/zigbee2mqtt-adapter \
      --plugin-dir var/plugins --allow-unsigned --force
   ./target/release/iotctl rule add examples/rules/lights-on-by-intent.yaml \
      --rules-dir var/rules
   ```

4. Install Zigbee2MQTT outside this repo, following [its Windows guide](https://www.zigbee2mqtt.io/guide/installation/05_windows.html). Use 2.14.4 or newer; it contains the fix for Sonoff sticks that kept restarting on Windows ([background](https://forum.ewelink.cc/t/zigbee2mqtt-fails-to-start-with-sonoff-dongle-on-windows-issue-and-its-solution/207791)).

   Zigbee2MQTT needs a newer pnpm than this repo. If `pnpm` is already installed, leave it alone and skip the guide's `corepack enable`. Run these in the Zigbee2MQTT folder instead; `corepack` picks the version Zigbee2MQTT asks for:

   ```bash
   corepack pnpm install --frozen-lockfile
   corepack pnpm run build
   ```

   Repeat both after every update. The build that Zigbee2MQTT otherwise runs by itself calls plain `pnpm` and fails with `packages field missing or empty` if that is an old version.

5. Copy [`configuration.example.yaml`](../../deploy/zigbee2mqtt/configuration.example.yaml) to Zigbee2MQTT's `data/configuration.yaml` and correct the three certificate paths. With that file in place the first-run setup page is skipped.

## When the stick arrives

1. Plug it in, ideally on a USB extension cable: USB 3 ports and the PC itself disturb 2.4 GHz. Find its port in Device Manager under *Ports (COM & LPT)*. Don't assume it is `COM4` from the example: Bluetooth often has ports there too, so pick the one that appears when you plug the stick in. If nothing shows up, install the USB-serial driver for the chip Device Manager names.
2. Put that port in `serial.port` and start Zigbee2MQTT from its folder with `corepack pnpm start`. The log should reach `Zigbee2MQTT started!`.
3. Start the services: `bash tools/run-dev.sh`.
4. Open <http://127.0.0.1:8099>, press *Permit join*, and reset the bulb (usually off and on 5–6 times; check the bulb's manual).
5. Rename the bulb to **`kitchen-bulb`**. The example rule looks for that name. Use lowercase letters, digits, `-` and `_`.
6. Switch it:

   ```bash
   ./target/release/iot-voice send "turn on the kitchen light"
   ```

7. `./target/release/iotctl device list` should show `zigbee2mqtt  kitchen-bulb`.

The panel's *Devices* page shows a switch for the bulb, and sliders if it reports brightness or colour. A rule can set them too:

| Subject | Payload |
|---|---|
| `cmd.zigbee2mqtt.<name>.brightness` | `{"action": "set_value", "value": 40}` (percent, 1-100) |
| `cmd.zigbee2mqtt.<name>.color` | `{"action": "set_value", "value": {"hue": 120, "saturation": 80}}` (0-360, 0-100) |

White tone (colour temperature) is not implemented.

## If it doesn't work

Follow the message from left to right and find where it stops.

| Check | If it fails |
|---|---|
| `var/iot-gateway.log` shows `login required` and `listening` | The gateway needs its login settings. Start it with `tools/run-dev.sh`. |
| `iotctl ping` | `docker logs iot-nats`. After an update from before ADR-0016, run `./tools/devcerts/mint.sh` again. |
| `var/iot-automation.log` shows `"loaded":1` | The rule isn't in `var/rules`. The engine reads rules only at startup. |
| `var/iot-plugin-host.log` shows `bus subscription active` | The plugin isn't in `var/plugins`, or it was dead-lettered. Reinstall with `--force`. |
| `docker logs iot-nats` has no `Permissions Violation` | A service uses a subject it has no permission for. See the table in `crates/iot-cli/src/nats.rs`. |
| `docker logs iot-mosquitto` shows `u'zigbee2mqtt'` connected | Certificate paths in `configuration.yaml`. |
| Zigbee2MQTT starts | `HOST_FATAL_ERROR` means it can't talk to the stick: wrong COM port, another program has it open, `rtscts` is on, or the firmware is too old. Zigbee2MQTT [recommends 7.4.4 or newer](https://www.zigbee2mqtt.io/guide/adapters/emberznet.html) for the ZBDongle-E. |

The second stick makes a good spare. Two coordinators can't share one Zigbee network.
