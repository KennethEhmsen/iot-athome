# Example automation rules

The `iot-automation` engine loads YAML rules from a configurable
directory at startup. These examples show the canonical shapes the
engine recognises:

| File | Trigger family | Demonstrates |
|------|---------------|--------------|
| `kitchen-fan-hot.yaml` | `device.>` (M3) | Sensor-state → device command, with a CEL `when` clause |
| `lights-on-by-intent.yaml` | `command.intent.>` (M5b W5) | Voice-or-UI intent → device command. Mirror of how `iot-voice send "turn on the kitchen light"` makes a real bulb light up. |
| `cancel-on-intent.yaml` | `command.intent.>` (M5b W5) | System-cancel intent → broadcast a stop signal on `cmd.system.cancel` |

## Loading

The engine reads every `*.yaml` in its rules directory at startup
(`/var/lib/iotathome/rules`, or `IOT_RULES_DIR`). A rule that doesn't
compile is logged and skipped. Install one and restart:

```sh
iotctl rule add examples/rules/lights-on-by-intent.yaml
systemctl restart iot-automation
```

The engine needs a bus connection (`bus` in the config files, or
`IOT_BUS__URL`, `IOT_BUS__CA_PATH`, `IOT_BUS__CLIENT_CERT_PATH`,
`IOT_BUS__CLIENT_KEY_PATH` and `IOT_BUS__PUBLISHER`) and exits without one.
`iot-plugin-host` takes the same settings.

## Commanding a device

Publish on `cmd.<plugin>.<device>.<entity>` with an `action`. For Zigbee
devices, `<device>` is the zigbee2mqtt friendly name in lowercase, and the
supported entity is `switch`, with the actions `on`, `off` and `toggle`:

```yaml
actions:
  - !publish
    subject: cmd.zigbee2mqtt.kitchen-bulb.switch
    iot_type: iot.device.v1.Command
    payload: { action: "on" }
```

Use friendly names made of letters, digits, `-` and `_`. The result comes
back as `true`/`false` on `device.zigbee2mqtt.kitchen-bulb.switch.state`.

To use values from the trigger, write `payload_template` instead of
`payload`: JSON where strings may contain `{{trigger}}` or
`{{payload.<path>}}`. A string that is only a placeholder keeps the value's
type, so `"{{payload.value}}"` can become a number.

## Testing one before deploying

```sh
iotctl rule test examples/rules/lights-on-by-intent.yaml \
  --subject 'command.intent.lights.on' \
  --payload '{"domain":"lights","verb":"on","args":{"target":"kitchen"},"raw":"turn on the kitchen light","confidence":0.95}'
```

`iotctl rule test` evaluates the rule and prints what it would publish,
without touching the bus — fast iteration on rule YAML before commit.

## Sending a test intent end-to-end

```sh
# Brings the action up via the real bus. Requires the dev stack running
# (`just dev`) and `iot-voice` configured for it.
iot-voice send 'turn on the kitchen light'
# Watch the bus to see the rule fire:
nats sub 'cmd.>' &
nats sub 'command.intent.>' &
```
