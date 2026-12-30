# Example automation rules

The `iot-automation` engine loads YAML rules from a configurable
directory. These examples show the canonical shapes the
engine recognises:

| File | Trigger family | Demonstrates |
|------|---------------|--------------|
| `kitchen-fan-hot.yaml` | `device.>` (M3) | Sensor-state → device command, with a CEL `when` clause |
| `hall-light-on.yaml`, `hall-light-off.yaml` | `state` | Motion → light, off five minutes after the last motion |
| `overcast-lamp-on.yaml`, `overcast-lamp-off.yaml` | `device.weather.>` | Weather and time of day → lamp, with `inputs`, `now` and `fire: becomes_true` |
| `good-morning.yaml` | `at` | Clock time and `house.mode` → new house mode |
| `lights-on-by-intent.yaml` | `command.intent.>` (M5b W5) | Voice-or-UI intent → device command. Mirror of how `iot-voice send "turn on the kitchen light"` makes a real bulb light up. |
| `cancel-on-intent.yaml` | `command.intent.>` (M5b W5) | System-cancel intent → broadcast a stop signal on `cmd.system.cancel` |

## Loading

The engine reads every `*.yaml` in its rules directory
(`/var/lib/iotathome/rules`, or `IOT_RULES_DIR`) and notices changes within a
couple of seconds. A rule that doesn't compile is logged; if it worked before
the edit, the old version stays in use.

Rules can also be made in the panel, under Rules, by an administrator. They
are the same files. The panel's form can't keep comments, so it opens a file
that has them as YAML.

```sh
iotctl rule add examples/rules/lights-on-by-intent.yaml
```

The engine needs a bus connection (`bus` in the config files, or
`IOT_BUS__URL`, `IOT_BUS__CA_PATH`, `IOT_BUS__CLIENT_CERT_PATH`,
`IOT_BUS__CLIENT_KEY_PATH` and `IOT_BUS__PUBLISHER`) and exits without one.
`iot-plugin-host` takes the same settings.

## A rule

```yaml
id: hall-light-off            # required, unique
name: Hall light off
enabled: true
inputs:                       # values the rule watches or looks at
  motion: device.zigbee2mqtt.hall-motion.occupancy.state
triggers:                     # required: any of these wakes the rule
  - { state: motion, to: false, for: 5m }
when: "now.hour < 23"         # condition; always true if left out
fire: every_message
mode: restart
actions:                      # required, in order
  - !light { target: zigbee2mqtt/hall-bulb, on: false }
```

### Triggers

| Trigger | Wakes the rule when |
|---------|---------------------|
| `{ state: motion }` | the input's value changes |
| `{ state: motion, to: true }` | it becomes this value |
| `{ state: temp, above: 25 }`, `below: 18` | it crosses the limit |
| `{ state: motion, to: false, for: 5m }` | it has been so for this long |
| `{ event: button, value: single }` | the input sends this value, also twice in a row. For buttons. |
| `{ at: "22:30", days: [mon, fri] }` | the clock shows this. Every day without `days`. |
| `{ sun: sunset, offset: -20m }` | the sun sets (or `sunrise`), plus or minus the offset |
| `{ scene: film }` | this scene is started, by anyone |
| `{ house: night }` | the house mode changes to `home`, `away` or `night` |
| `device.weather.home.cloud_cover.state` | any message arrives on this subject |

- Durations look like `30s`, `5m`, `1h30m`.
- The first value an input ever has isn't a change, and neither are the last
  known values the engine reads at startup.
- `for` keeps counting through a restart of the engine. If the time ran out
  meanwhile, the rule runs at startup.
- A clock time or sunset missed by more than 5 minutes is skipped.
- `sun` needs a location: `location` in the engine's config, or the weather
  plugin's.

### Conditions

`when` is a [CEL](https://cel.dev) expression over:

- each input by its name: `motion.value`, `motion.known` (has it ever
  reported?) and `motion.age_s` (seconds since it was measured)
- `payload`, the message that woke the rule
- `now.hour` (0-23), `now.minute` and `now.weekday` (`"mon"`), local time
- `sun.elevation`, degrees above the horizon
- `house.mode`: `"home"`, `"away"` or `"night"`

An expression that needs an input that hasn't reported doesn't hold.

`fire: becomes_true` runs the rule when `when` becomes true, and not again
until it has been false. The default, `every_message`, runs it every time it
is woken while `when` is true.

### Actions

| Action | Does |
|--------|------|
| `!light { target: zigbee2mqtt/<device>, on, brightness, color, transition }` | sets a light in one message. Brightness 1-100, color `{ hue: 0-360, saturation: 0-100 }`. |
| `!scene film` | starts the scene with this id. See [`../scenes`](../scenes). |
| `!house night` | changes the house mode |
| `!wait 2m` | pauses. The rest runs even if the engine restarts meanwhile. |
| `!require "motion.value == false"` | stops here unless this holds now |
| `!publish { subject, iot_type, payload }` | sends any message, see below |
| `!log { level, message }` | writes to the engine's log |

`mode` decides what happens if the rule is woken while a run of it waits:
`restart` (default) drops the waiting run, `single` ignores the new one and
`queued` runs them one after the other, up to 10.

A rule that runs more than 60 times in a minute is paused for 10 minutes, and
the engine sends an alert on `alert.warning.automation`.

## Why did it (not) run?

```sh
iotctl rule trace hall-light-off --db var/automation.db
```

shows the latest runs, and the times it was woken but didn't run, with the
reason and the values at that moment. What rules sent is also in the audit log
(`automation_audit_path`).

## Commanding a device

Publish on `cmd.<plugin>.<device>.<entity>` with an `action`. For Zigbee
devices, `<device>` is the zigbee2mqtt friendly name in lowercase. `switch`
takes `on`, `off` and `toggle`; `!light` covers the rest:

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

Give the last known value of each of the rule's `inputs`; the one that wakes it
gets the payload, and one left out counts as not reported yet.
`--time` and `--sun-elevation` try another time of day, `--house` another house
mode:

```sh
iotctl rule test examples/rules/overcast-lamp-on.yaml --time 12:00 \
  --payload '{"value":95}' --inputs '{"daylight":{"value":true}}'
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
