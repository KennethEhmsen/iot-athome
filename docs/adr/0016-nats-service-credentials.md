# ADR-0016: NATS Credentials for Services and Plugins

- **Status:** Accepted
- **Date:** 2026-12-29
- **Supersedes:** the "Superseded" section of [ADR-0011](0011-dev-bus-auth.md), which described this as finished

## Context

M5a moved the dev broker to operator-JWT auth but the result was never run against a real nats-server. Three things were wrong:

- `resolver.conf` gave the broker the operator's public key. The `operator:` directive wants a JWT, so nats-server exited at startup. JetStream also needs a system account, which was missing.
- User JWTs left out `subs`, `data` and `payload`. The server reads a missing limit as 0, so a client could connect but not publish or subscribe.
- Only plugins got credentials. In operator mode a client certificate alone is refused, so the registry, gateway, plugin host, rule engine, voice daemon and `iotctl` could not connect.

## Decision

- `iotctl nats bootstrap` writes a self-signed operator JWT and a system account into `resolver.conf`. Nobody can log in to the system account; its key is discarded.
- `iotctl nats mint-services` writes `creds/<service>.creds` for each first-party service. The subject lists live in one table in `crates/iot-cli/src/nats.rs` and hold only what that service uses. The gateway, which faces the network, can read state and send `cmd.zigbee2mqtt.*.switch`, `.brightness` and `.color`, which the panel's light controls need. It cannot send any other command.
- An empty permission list is written as an explicit deny. NATS treats an empty allow-list as "allow everything".
- Credentials last 90 days. `iot_bus::Bus` reads the creds file again on every reconnect. The broker disconnects a client when its JWT expires, so replacing the file is all a renewal takes.
- The plugin host opens one connection per plugin with that plugin's `nats.creds`, so the broker enforces the manifest's subjects as well as the host. Plugins without the file share the host's connection.
- Given the account seed (`IOT_NATS_ACCOUNT_SEED`), the host re-issues a plugin's creds when less than 30 days are left, when they are missing, or when they come from a replaced trust root. The plugin keeps its key and its subjects. Without the seed nothing is renewed, and the host says so at startup.
- The broker container gets only the files it reads. It no longer sees the operator, account or CA private keys.

## Consequences

- A service that starts using a new subject needs it added to the table. Otherwise the broker drops the message, and the client only sees a "permissions violation" in its log. This includes rules: the rule engine may publish on `cmd.>`, `automation.>`, `alert.>` and `sys.automation.>`.
- `tests/broker_auth.rs` in `iot-cli` boots nats-server on the shipped `nats.conf`, so a trust root the broker refuses now fails CI.
- `just certs` replaces a trust root from before this change. The plugin host re-issues creds for plugins installed under the old one.
- A host with the account seed can mint credentials for any subject. A deployment that does not want that leaves the seed out and renews with `iotctl nats mint-user`.
- Mosquitto and Envoy run as root inside their dev containers, because the dev keys are readable only by the user who minted them. This applies to the dev stack only.

## Alternatives considered

- **24-hour creds, renewed hourly.** Leaked creds die sooner, but a host without the seed would lose its plugins every day, and services would need a renewal job of their own.

- **Map client certificates to NATS users (`verify_and_map`).** Not available together with operator-JWT auth.
- **One shared credential for all services.** Simpler, but a compromised gateway could then send every command and fake device state, not just control Zigbee lights and plugs.
