# ADR-0018: The Panel on the Home Network

- **Status:** Accepted
- **Date:** 2026-12-30

## Context

The panel answered only on the machine that runs it. Phones and tablets need it over the home network, and that needs HTTPS: the login (PKCE) and the offline cache work only in a secure context, and the token would otherwise cross the Wi-Fi readable.

Envoy already terminated TLS on port 8443, but it did not serve the panel, passed on the login of Keycloak's master realm, and wrote every URL to the traces, `/stream`'s token included.

## Decision

- **Off by default.** Envoy listens on 127.0.0.1 until `tools/lan.sh` opens it. The script writes `deploy/compose/.env`, which compose reads by itself, so the usual start commands keep working. The home network only: no port forwarding, no public name.
- **One address for everything.** Envoy serves the built panel (nginx, in the compose profile `lan`), the API, the stream and the `iotathome` realm. The master realm and the admin console get a 404.
- **Two issuers, one realm.** Keycloak has no fixed hostname, so `iss` is the address the browser used. The gateway accepts exactly two: `issuer_url` (this machine) and `public_issuer_url` (the home network). Keys always come from `issuer_url`. The panel on `localhost:5173` works as before, also without a network.
- **A CA that can sign nothing more.** A phone that trusts a CA trusts everything it signs. `lan.sh` makes a CA, signs one certificate and deletes the CA's key. The dev CA, whose key stays on disk, never goes on a phone.
- **No tokens in traces.** Envoy traces `/api/` only.
- **Services without a login answer on this machine only**: Envoy's admin port, NATS monitoring, Grafana, Prometheus, Loki, Tempo and TimescaleDB. They were open to the network.

## Consequences

- A new certificate means installing a new CA on every phone. That happens after 825 days, or when the host name changes to one the certificate lacks. The certificate also covers the addresses the machine had when it was made.
- `<name>.local` needs Android 12 or newer. The fallback is an IP address, which should be reserved in the router.
- Anyone on the Wi-Fi reaches the sign-in page. Keycloak locks an account for a while after repeated failures.
- A caller can make Keycloak issue tokens under another host name by sending one. The gateway refuses those.

## Alternatives considered

- **A public certificate (Let's Encrypt).** No CA on the phones, but it needs a domain, a DNS provider's API key on the machine, and puts the name in public logs.
- **Tailscale or a similar VPN.** Also works away from home, but adds an outside service.
- **One fixed Keycloak hostname.** No second issuer, but the panel on the machine itself would then depend on the network and the certificate.
