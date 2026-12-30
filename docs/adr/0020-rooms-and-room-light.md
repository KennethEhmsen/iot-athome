# ADR-0020: Rooms and Automatic Light

- **Status:** Accepted
- **Date:** 2026-12-30

## Context

"Light on when I come in, off when I leave" can be written as rules, but getting it right takes four or five of them per room: warn before the light goes off, don't fight a person who used the switch, follow the time of day. Each home would copy and adapt them. A device's `rooms` was free text that nothing used.

## Decision

- **Room light is its own feature** in the automation engine, one state machine per room: *empty*, *auto*, *dimming*, *manual*. It is built and tested once, and a room only has settings.
- **A lamp that does something we didn't ask for was changed by someone else**: a person, a rule or a scene. The room then keeps its hands off. Light turned off stays off until the room has been empty for `off_after`. Light turned on goes off after `manual_hold` of empty room.
- **The settings are YAML files**, one per room, like rules. The panel writes the same files, through the engine, which checks them. State goes in the engine's database, so a restart continues the wait.
- **The panel reaches the engine through the gateway and gRPC** (`AutomationService`, `127.0.0.1:50052`), as it does the registry. Settings travel as JSON, so that their shape is defined in one place.
- **Rooms live in the registry**: an id that never changes, made from the first name, and a name and icon that can. `SetDeviceRooms` changes a device's rooms and nothing else; `UpsertDevice` replaces the whole record.
- **Dark is decided by a light sensor, else by the sun.** With neither, the light stays off and the panel says why.

## Settings

`<room_lights_dir>/hall.yaml`. Only the first three are required; the rest show their defaults, except `lux`.

```yaml
room: hall
occupied_by: [device.zigbee2mqtt.hall-motion.occupancy.state]
lights: [zigbee2mqtt/hall-bulb]
enabled: true
only_when_dark: true
lux: device.zigbee2mqtt.hall-motion.illuminance.state
dark_below: 40          # lux
off_after: 5m
dim_before_off: 30s     # null: no warning
manual_hold: 60m
levels:                 # percent, by time of day
  - { from: "00:00", brightness: 80 }
```

`iotctl rule trace room:hall` shows what the room did and why.

## Consequences

- The gRPC port has no login of its own, like the registry's, so it must stay on the machine.
- Deleting a room needs the engine to be running, because its light settings go first.
- A motion sensor that dies while it reports motion would keep the light on for ever. After 4 hours of silence it no longer counts.
- Only lights behind an adapter that takes the combined `light` command can be used. Today that is Zigbee.
- Only administrators change rooms and their settings. Everyone can use the light ([ADR-0022](0022-rules-in-the-panel.md)).

## Alternatives considered

- **A set of generated rules per room.** One mechanism less, but "a person touched it" needs state that rules don't have, and editing one of the generated rules would break the rest.
- **Rooms as YAML, too.** They would then have two owners, as devices are in the registry.
