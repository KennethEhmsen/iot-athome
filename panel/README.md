# Panel

The IoT-AtHome web panel and Command Central kiosk surface.

## Stack

- Vite 6 + React 18 + TypeScript 5
- Tailwind CSS 3
- `react-router-dom` for routing
- `oidc-client-ts` for Keycloak OIDC (PKCE) 
- `vite-plugin-pwa` for service worker + offline cache (design §6)
- Vitest + `@testing-library/react` for unit tests

## Dev

```bash
pnpm install
pnpm dev           # http://127.0.0.1:5173
pnpm test
pnpm build
pnpm lint
```

Vite proxies `/api/*` to `http://127.0.0.1:8081` (iot-gateway) and `/stream` to the matching WebSocket endpoint. Start the gateway with `just dev` and the Rust services.

## Kiosk shell

The Electron / WPE kiosk shell lands in M3.5. The PWA already supports install-to-homescreen on tablets through the service worker — not a proper kiosk lock-down, but usable as a "shared display" surface today.

## Auth

Nothing but the sign-in page shows until you sign in ([ADR-0017](../docs/adr/0017-panel-login.md)). Dev Keycloak seeds the users `admin`, `operator` and `user`; their password is `IOT_DEV_PASSWORD` in `tools/devcerts/generated/keycloak/keycloak.env`. All three can do the same today: the gateway checks who you are, not your role.

| Variable | Value |
|---|---|
| `VITE_OIDC_AUTHORITY` | The issuer's URL. `.env.development` sets the dev Keycloak for `pnpm dev`; `.env.production` sets a path on the panel's own address for `pnpm build`, because Envoy serves both. |
| `VITE_OIDC_CLIENT_ID` | Default `iot-panel` |

To work without a login, set `VITE_OIDC_AUTHORITY` to an empty value and start the gateway with `IOT_ALLOW_ANONYMOUS=true`.
