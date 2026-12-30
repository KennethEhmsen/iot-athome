# Dev Certificates

Local-only mTLS certs for the dev loop. See [ADR-0006](../../docs/adr/0006-signing-key-management.md) for the real signing hierarchy.

## Usage

```bash
just certs         # mint (idempotent)
just certs-reset   # wipe and re-mint
```

The script generates:

- `generated/ca/` — dev root CA.
- `generated/nats/` — also holds the NATS trust root (`operator.nk`, `iot-account.nk`) and `creds/<service>.creds`, the bus login for each service. Creds last 90 days; `just certs` renews them, and running services pick up the new file when they reconnect. See [ADR-0016](../../docs/adr/0016-nats-service-credentials.md).
- `generated/keycloak/keycloak.env` — random passwords for the dev Keycloak's admin and for the panel's users. Kept across runs.
- `generated/lan/iot-athome-ca.crt` — for phones, made by `tools/lan.sh`, which also replaces Envoy's certificate. Its key is not kept. See [the guide](../../docs/runbooks/phone-access.md).
- `generated/<component>/` — per-service key + cert (NATS, Mosquitto, Gateway, Registry, Envoy, Panel, client).

All SANs include `localhost` and `127.0.0.1` so dev tools work without `/etc/hosts` fuss. Component DNS names resolve via docker-compose's service names.

## What this is NOT

- **Not** production keys — ADR-0006 describes a YubiKey-held hierarchy with Sigstore + TUF. None of that runs here.
- **Not** acceptable in release artifacts — the dev/prod gate is enforced in the signature verification code.
- **Not** checked in — `generated/` is `.gitignore`d.

## Trust

Adding `generated/ca/ca.crt` to your OS trust store makes the dev loop frictionless (no curl `-k`, no browser warnings on the panel). Example:

- macOS: `sudo security add-trusted-cert -d -r trustRoot -k /Library/Keychains/System.keychain tools/devcerts/generated/ca/ca.crt`
- Linux (Debian/Ubuntu): copy to `/usr/local/share/ca-certificates/iot-athome-dev.crt` and `sudo update-ca-certificates`.
- Windows: `certutil -addstore -f ROOT tools\devcerts\generated\ca\ca.crt` (Admin PowerShell).

Remove the cert when you stop working on the project.
