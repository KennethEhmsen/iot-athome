# Example scenes

A scene is a file in the engine's scenes directory (`/var/lib/iotathome/scenes`,
or `IOT_SCENES_DIR`). The panel writes the same files when you save the light as
a scene, and changes to them take effect within a couple of seconds.

- `film.yaml`: the lamps of one room
- `good-night.yaml`: the whole house, and the house mode

Start one from the panel, from a rule with `!scene film`, or with
`iot-voice send 'activate the film scene'`.
[ADR-0021](../../docs/adr/0021-scenes-and-house-mode.md) lists the fields.
