# Weather

Publishes the current weather for one location from [Open-Meteo](https://open-meteo.com/), which needs no account or key. The host wakes the plugin when it starts and then every 10 minutes.

| Subject | Unit |
|---|---|
| `device.weather.<name>.temperature.state` | °C |
| `device.weather.<name>.humidity.state` | % |
| `device.weather.<name>.pressure.state` | hPa, at sea level |
| `device.weather.<name>.wind_speed.state` | m/s |
| `device.weather.<name>.precipitation.state` | mm in the last 15 minutes |
| `device.weather.<name>.cloud_cover.state` | % |
| `device.weather.<name>.daylight.state` | `true` while the sun is up |

`at` is the time the values apply to, not the time they were fetched.

## Set the location

The plugin does nothing until it has a location. In the dev loop, put this in `var/dev.env`, which git ignores, and restart with `bash tools/run-dev.sh`:

```bash
IOT_PLUGIN_CONFIG='{weather-poller={latitude=55.68,longitude=12.57}}'
```

Or in `/etc/iotathome/local.toml`:

```toml
[plugin_config.weather-poller]
latitude = 55.68
longitude = 12.57
```

| Setting | |
|---|---|
| `latitude`, `longitude` | Required. Decimal degrees with a point. Two decimals are within about a kilometre, and they are sent to Open-Meteo. |
| `name` | The device's name on the bus and in the panel. Default `home`. |
| `api_url` | For your own Open-Meteo server. Must also be allowed in the manifest's `net.outbound`. |

## Build and install

```bash
(cd plugins/weather-poller && cargo build --release)
cp plugins/weather-poller/target/wasm32-wasip2/release/weather_poller.wasm \
   plugins/weather-poller/plugin.wasm
./target/release/iotctl plugin install plugins/weather-poller \
   --plugin-dir var/plugins --allow-unsigned --force
```

`var/iot-plugin-host.log` shows `published 7 values` when it works. Otherwise it shows a warning with one of these codes, and the plugin tries again at the next tick:

| Code | Meaning |
|---|---|
| `weather.config_invalid` | A setting is missing or wrong. The message names it. |
| `net.transport` | No answer from Open-Meteo: network, DNS or timeout. |
| `weather.http_status` | Open-Meteo refused the request. |
| `weather.bad_response` | The answer wasn't weather. |

Tests: `cargo test --target x86_64-unknown-linux-gnu` here (use your own host's target), and `cargo test -p iot-plugin-host --test weather` for the whole path.

## Control lights with it

[`overcast-lamp-on.yaml`](../../examples/rules/overcast-lamp-on.yaml) and [`overcast-lamp-off.yaml`](../../examples/rules/overcast-lamp-off.yaml) turn a lamp on while it is overcast. See [the rules guide](../../examples/rules/README.md#combining-values).

## Terms

Open-Meteo's free API is for non-commercial use, and its data is [CC BY 4.0](https://open-meteo.com/en/licence): credit Open-Meteo where you show it to others.
