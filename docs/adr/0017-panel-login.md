# ADR-0017: Login for the Panel and Gateway

- **Status:** Accepted
- **Date:** 2026-12-30

## Context

Since the panel got a switch, anyone who could reach the gateway could turn lamps on and off. The gateway could check OIDC tokens and the panel had a sign-in button, but the whole chain had never run:

- The dev Keycloak did not start. The seeded password broke the realm's own password policy, so the import failed.
- The realm file listed its own client scopes, which makes Keycloak leave out the built-in ones (`profile`, `email`, `roles`). Tokens had no `sub`, and nothing put `iot-gateway` in `aud`.
- `jsonwebtoken` 10 was built without a crypto backend and panicked on the first token.
- A token without any `aud` or `iss` claim would have been accepted.
- A gateway with a broken config fell back to defaults, which meant no login.

## Decision

- **Login is the default.** The gateway refuses to start without `[oidc]`, unless `allow_anonymous = true`. A config it can't read also stops it. `/healthz` and `security.txt` stay open.
- **RS256 on `ring`.** The gateway gives `jsonwebtoken` a small backend that verifies RS256 and refuses everything else.
- **`exp`, `iss` and `aud` are required.** The realm adds `iot-gateway` to the audience of the panel's tokens.
- **A stream lives as long as its token.** The gateway closes `/stream` when the token expires. The panel renews its token a minute before that and reconnects with the new one.
- **The panel shows only the sign-in page** until someone is signed in, and deletes its offline copy of the device list on sign-out.
- **No known passwords.** `mint.sh` generates Keycloak's passwords, and Keycloak's port is bound to 127.0.0.1.

## Consequences

- Run `tools/devcerts/mint.sh` again after this change. Without `keycloak.env`, compose does not start.
- Tokens last 5 minutes and a session at most 10 hours, so a panel that is always on needs a sign-in every day. The limits are `ssoSessionIdleTimeout` and `ssoSessionMaxLifespan` in the realm.
- When the panel reconnects its stream, about every 5 minutes, the switches are locked for half a second.
- The token is in the stream's URL, because browsers can't send headers with a WebSocket. A proxy that logs URLs must leave `/stream` out.
- Signing out ends the session in Keycloak. A copied token still works until it expires.
- Roles are in the token. The gateway uses `iot-admin` ([ADR-0022](0022-rules-in-the-panel.md)).

## Alternatives considered

- **`aws-lc-rs` or `rsa` as crypto backend.** The first adds another C build, the second has an open timing advisory (RUSTSEC-2023-0071).
- **Login in Envoy.** The gateway would be open to anything that goes around Envoy, and the dev panel does.
- **One shared password in the gateway.** Simpler, but no names, no lockout and no way to remove one person.
