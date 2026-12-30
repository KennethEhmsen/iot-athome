# ADR-0021: Scenes and House Mode

- **Status:** Accepted
- **Date:** 2026-12-30

## Context

People want to set several lamps with one tap or sentence, and to get back what they had. Rules want to know whether the house is awake, asleep or empty. The voice service already published `command.intent.scenes.activate`, and nothing listened.

## Decision

- **A scene is a list of lamps and how each should look**, in one YAML file. It has no triggers and no conditions; those belong in rules, which can start a scene.
- **The automation engine runs scenes**, because a person, a voice command and a rule must all start the same thing, and because only the engine has every lamp's last report.
- **A scene is made by saving the light as it is.** There is no editor for colours in it: the lamps are the preview.
- **A scene is active while the lamps look like it.** This is worked out from what lamps report, not remembered, so it stops being active when someone changes a lamp.
- **Undo goes one step back.** The lamps' look is stored just before a scene starts, in the database. Starting a scene that is already active doesn't replace it.
- **One lamp that fails doesn't stop the rest.** A lamp that hasn't obeyed in time is asked once more, then named in the panel.
- **A scene counts as a person's choice for room light** (ADR-0020): the room keeps its hands off as if someone had used the switch.
- **The house mode is `home`, `away` or `night`**, one value in the engine's database. People, scenes and rules set it. It is not an alarm, and nobody is detected as away.

## A scene

`<scenes_dir>/film.yaml`; `id`, `name` and `lights` are required.

```yaml
id: film
name: Film
icon: television
room: living-room       # without one, it is for the whole house
transition: 2s
house: night            # also set the house mode
lights:
  zigbee2mqtt/living-room-ceiling: { on: false }
  zigbee2mqtt/living-room-lamp: { brightness: 15, color: { hue: 30, saturation: 70 } }
```

Rules get the triggers `{ scene: film }` and `{ house: night }`, the actions `!scene film` and `!house night`, and `house.mode` in conditions. Rules that start each other in a circle are stopped by the limit of 60 runs a minute (ADR-0019).

`iotctl rule trace scene:film` and `iotctl rule trace house` show what happened and who asked.

## Consequences

- Everyone who can sign in can start scenes. Only administrators change them ([ADR-0022](0022-rules-in-the-panel.md)).
- Only lights behind an adapter with the combined `light` command can be in a scene. Today that is Zigbee.
- A scene whose room is deleted stays, and is shown with those for the whole house.
- "Lights off" in the panel leaves plugs alone, unless a scene in the room uses them as a lamp.
- Voice finds a scene by its id or name. The intent parser only knows English sentences.

## Alternatives considered

- **Zigbee's own scenes**, stored in the bulbs. Faster and without a ripple between lamps, but tied to one protocol, and invisible to the panel and rules.
- **Scenes as rules without triggers.** A rule can wait and branch, so "is it active" and "undo" would have no answer.
