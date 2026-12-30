# ADR-0019: Automation Engine with Memory and Timers

- **Status:** Accepted
- **Date:** 2026-12-30

## Context

Rules could react to a message, and nothing else. "Turn the light off five minutes after the last motion" needs a timer, and a timer that dies with the process leaves the light on. Nobody could tell afterwards why a rule had or hadn't run, and every edit needed a restart.

Rooms, scenes and a rule editor in the panel are to be built on this engine.

## Decision

- **One task, one event at a time.** `Core` takes messages, clock ticks and new rules in turn, so a rule never sees half a change. It has no bus and no clock of its own; tests pass both in.
- **Rules stay YAML files.** The engine looks at the directory every second. A rule whose text changed starts over; the others keep their timers.
- **Timers, waiting runs and traces go in SQLite**, in the engine's own file. The bus stays the source of device state: at startup the engine reads each device's last value from the `DEVICE_STATE` stream, without waking any rule.
- **Overdue durations and waits run at startup. Missed clock times don't**, unless by less than 5 minutes. A lamp left on should still go off, but a lamp meant for 22:30 shouldn't come on the next morning.
- **A state trigger needs a change** from a known value. Sensors repeat themselves, and the first report after a start says nothing about when it happened.
- **Lights get one combined command** (`cmd.<plugin>.<device>.light`, action `apply`), so a lamp doesn't come on at the old brightness first.
- **No publish while disconnected.** The NATS client would queue it, and a light that switches minutes later is worse than an error in the trace.
- **A rule that runs over 60 times a minute is paused** for 10 minutes.
- **Every run that acts is in the engine's audit log.** Traces are for finding faults: the latest 50 per rule, and repeats of the same "did not run" share one.

## Consequences

- The `automation` bus login needs to read the stream. Run `iotctl nats mint-services` again, which `tools/run-dev.sh` does.
- A crash in the middle of a run after a `!wait` repeats the actions since that wait. Commands say what the state should be, so a repeat is harmless, except for `toggle`.
- Actions of one rule delay the others while they are being sent. They are bus publishes, so that is short.
- The files must be on a disk that survives a restart: `automation_db` and `automation_audit_path`.

## Alternatives considered

- **Timers in a JetStream key-value bucket.** No new file, but no queries for traces, and timers would depend on the broker's storage.
- **Rules in the database.** Easier for the panel, but loses hand editing and version control. The panel can write the files.
- **Embedding a scripting language.** More power than a home needs, and nothing a form in the panel could show.
