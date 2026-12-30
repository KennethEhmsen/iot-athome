# 433 MHz sensors

Publishes what [rtl_433](https://github.com/merbanan/rtl_433) hears through an RTL-SDR receiver. It can only listen, not send.

Weather stations and other sensors rtl_433 knows by name appear by themselves. Cheap door contacts, leak sensors and smoke alarms (EV1527, HS1527 and similar chips) only send a number, so you have to say which number means what.

**Not a safety system.** A smoke alarm must work and be heard on its own; this only adds a message. These sensors don't confirm that they were heard, and don't tell when they stop working. The codes never change, so anyone nearby can record and replay them.

Tested with generated signals and the real rtl_433 decoder, not yet with real sensors.

## Start rtl_433

1. Give the stack a certificate for rtl_433: `./tools/devcerts/mint.sh`. It keeps the ones you have.
2. Get rtl_433 from [its releases](https://github.com/merbanan/rtl_433/releases). On Windows take the `win-x64` zip and use `rtl_433-rtlsdr-tls.exe`; the ones without `tls` can't log in to Mosquitto.
3. On Windows the receiver needs the WinUSB driver, installed with Zadig as in the [RTL-SDR guide](https://www.rtl-sdr.com/rtl-sdr-quick-start-guide/). Check that Zadig has the receiver selected before you replace anything: it can replace the driver of any USB device.
4. Start it from this repo's folder. In Git Bash:

   ```bash
   certs=tools/devcerts/generated
   rtl_433-rtlsdr-tls.exe -f 433.92M -R 0 \
     -X 'n=EV1527,m=OOK_PWM,s=450,l=1350,t=400,g=3000,r=20000,bits=25,repeats>=3,invert,unique,get=@0:{24}:code' \
     -F log -F json \
     -F "mqtts://localhost:8884,retain=0,events=rtl_433/events,tls_ca_cert=$certs/ca/ca.crt,tls_cert=$certs/rtl433/rtl433.crt,tls_key=$certs/rtl433/rtl433.key"
   ```

`-R 0` turns off rtl_433's own decoders. Several of them also recognise these sensors but disagree on what the numbers mean: what a Chuango DWC-102 sends when a door opens is "close" to the Kerui decoder. To also get a thermometer, add its number from `rtl_433 -R help`, such as `-R 40`.

The name `EV1527` and the topic `rtl_433/events` must be as written.

## Find the codes

Trigger the sensor: open the door, close it, wet the leak sensor's contacts, press the smoke alarm's test button. `var/iot-plugin-host.log` shows a line each time:

```
heard code abcde7, which no sensor in the settings has
```

The first five digits are the sensor, the last one is what happened. On a Chuango DWC-102 the last digit is normally `7` for open, `c` for closed, `3` for tamper and `d` for low battery, according to rtl_433's decoder. Older ones never send `c`.

## Name the sensors

In the dev loop, put the setting in `var/dev.env`, which git ignores, and restart with `bash tools/stop-dev.sh` and `bash tools/run-dev.sh`. If the weather plugin is already there, both go in the same line:

```bash
IOT_PLUGIN_CONFIG='{weather-poller={latitude=55.68,longitude=12.57},sdr433-adapter={sensors="front-door open=abcde7 closed=abcdec low=abcded; cellar wet=12345a; hall smoke=54321f"}}'
```

Or in `/etc/iotathome/local.toml`:

```toml
[plugin_config.sdr433-adapter]
sensors = "front-door open=abcde7 closed=abcdec low=abcded; cellar wet=12345a"
```

Names may have a-z, 0-9, `-` and `_`. A sensor that can't be read is left out, and the log says why (`sensor ignored`).

| Code | Publishes on `device.sdr433.<name>.…` |
|---|---|
| `open` and `closed` | `contact.state`: `true` is closed, as for Zigbee |
| `open` alone | `opened.state`: `true`, and `false` after five minutes. It doesn't know whether the door is still open. |
| `wet`, and `dry` if it sends one | `water_leak.state`. Without `dry` it goes back to `false` five minutes after the last signal, also if it is still wet. |
| `smoke` | `smoke.state`, `false` five minutes after the last signal |
| `tamper` | `tamper.state`, the same way |
| `low` | `battery_ok.state`: `0`, and `1` when the sensor has sent for a day without it |

A restart forgets the five minutes, so `water_leak`, `smoke`, `opened` and `tamper` start as `false`. `contact` keeps its last value until the door moves.

## Build and install

```bash
(cd plugins/sdr433-adapter && cargo build --release)
cp plugins/sdr433-adapter/target/wasm32-wasip2/release/sdr433_adapter.wasm \
   plugins/sdr433-adapter/plugin.wasm
./target/release/iotctl plugin install plugins/sdr433-adapter \
   --plugin-dir var/plugins --allow-unsigned --force
```

Tests: `cargo test --target x86_64-unknown-linux-gnu` here (use your own host's target), and `cargo test -p iot-plugin-host --test sdr433` for the path from MQTT to the bus.
