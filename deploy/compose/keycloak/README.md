# Keycloak (dev realm)

Imports the `iotathome` realm on first boot via `--import-realm`.

## What's seeded

| Entity | Value |
|---|---|
| Realm | `iotathome` |
| URL | `http://localhost:8080/realms/iotathome` |
| Admin console | `http://localhost:8080/` (`admin`, password `KC_BOOTSTRAP_ADMIN_PASSWORD`) |
| Password policy | 12+ chars, 1 digit, 1 upper, 1 special, not-username |
| Realm roles | `iot-admin` (may change rules, rooms and scenes), `iot-operator`, `iot-user`, `iot-guest` |
| Groups | `Administrators`, `Operators`, `Household` |
| Seeded users | `admin`, `operator`, `user` — all with password `IOT_DEV_PASSWORD` |

Both passwords are random per checkout. `tools/devcerts/mint.sh` writes them to `tools/devcerts/generated/keycloak/keycloak.env`. Keycloak reads them only when it creates the accounts; after that, change a password in the [account page](http://localhost:8080/realms/iotathome/account).

Its port answers on this machine only (`127.0.0.1:8080`). Envoy passes on the `iotathome` realm, but not the master realm or the admin console.

## If port 8080 is taken

Keycloak then runs but cannot be reached, and Docker may not report an error. Set `IOT_KEYCLOAK_PORT` to a free port, for example `8180`, before you start the dev stack, `tools/run-dev.sh` and `pnpm -C panel dev`. All three read it. On Windows, `setx IOT_KEYCLOAK_PORT 8180` sets it for every terminal you open afterwards.

## OIDC clients

- **iot-panel** — public client (PWA), PKCE S256, redirect URIs cover `localhost:5173` and `127.0.0.1:5173` (Vite dev), `localhost:8443` (Envoy), `panel.iot.local`, and `/*`: Keycloak's own address as the browser sees it, which is where the panel lives on the home network ([ADR-0018](../../../docs/adr/0018-panel-on-the-home-network.md)).
- **iot-gateway** — bearer-only resource server the audience `iot-gateway` expects. A mapper on `iot-panel` puts it in the panel's tokens.
- **iot-cli** — public native client with PKCE; loopback redirect for `iotctl login`.

## Reset

```bash
just dev-nuke    # wipes the keycloak-data volume; next `just dev` re-imports
```

## What's NOT in here

Everything production. ADR-0006 describes the real identity hierarchy (YubiKey-held roots, Sigstore keyless CI signing, TUF metadata). This realm file is dev-only and never ships with a release.
