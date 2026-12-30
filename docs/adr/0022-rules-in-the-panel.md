# ADR-0022: Rules in the Panel

- **Status:** Accepted
- **Date:** 2026-12-30

## Context

Rules were files that someone had to write and copy to the right directory (ADR-0019). People want to make one on their phone. As anyone in the house can sign in, that also needs a line between using the house and changing how it works.

## Decision

- **A rule stays a YAML file**, and the panel edits that file through the engine. A rule made by hand and one made in the panel are the same thing, so there is nothing to import or keep in step.
- **The panel has a form and YAML.** The form covers the triggers, conditions and actions of ADR-0019. What it has no fields for is shown and kept as it is.
- **The form names inputs itself.** People pick a device; the file gets a readable name for it.
- **A file with comments opens as YAML**, because the form would lose them. Turning a rule on or off keeps them.
- **The engine checks a rule before it is saved**, with the same code that loads it. A rule that doesn't compile is refused.
- **Test runs the condition against the house as it is now** and lists the steps. It sends nothing.
- **"Why?" is the engine's trace** of the rule: when it was started, what it saw, what it sent, and why it did nothing.
- **Two people can't overwrite each other.** A save carries the hash of the file as it was opened, and is refused if the file has changed since.
- **Only the role `iot-admin` changes rules, scenes, rooms and which devices are in them.** Everyone who can sign in may look, switch lamps, start scenes and set the house mode. The gateway enforces it; the panel hides what won't work.
- **Without a login configured, everyone is an administrator.** That is only possible when anonymous access is turned on.

## Consequences

- The dev realm's `user` can't change rules. Sign in as `admin`.
- Every save and delete is in the engine's audit log with the whole file.
- A rule can still compile and be wrong, for example with a misspelt field in a condition. Test and "Why?" show that; saving doesn't.
- Several alternatives in a condition ("this or that") are one expression in the form.
- `iot-operator` and `iot-guest` have no meaning in the gateway yet.
