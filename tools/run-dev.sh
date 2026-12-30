#!/usr/bin/env bash
# Boot the full local dev stack + all iot-* services with correct bus certs.
#
# Usage:
#   bash tools/run-dev.sh     # starts services in background, writes var/*.log
#
# The gateway requires a login from the dev Keycloak (ADR-0017). To run
# without one: IOT_ALLOW_ANONYMOUS=true bash tools/run-dev.sh, and start the
# panel with an empty VITE_OIDC_AUTHORITY.
#
# Services can then be stopped with `bash tools/stop-dev.sh`.

set -euo pipefail
cd "$(dirname "$0")/.."

CERTS="./tools/devcerts/generated"
EXE=""
[[ "${OS:-}" == "Windows_NT" ]] && EXE=".exe"
mkdir -p var

# Your own settings, such as the weather plugin's location. Not in git.
if [[ -f var/dev.env ]]; then
  set -a
  source var/dev.env
  set +a
fi

# `component` picks the client certificate, `service` the NATS creds.
common_bus_env() {
  local component="$1" service="$2"
  echo "IOT_BUS__URL=tls://127.0.0.1:4222"
  echo "IOT_BUS__CA_PATH=$CERTS/ca/ca.crt"
  echo "IOT_BUS__CLIENT_CERT_PATH=$CERTS/$component/$component.crt"
  echo "IOT_BUS__CLIENT_KEY_PATH=$CERTS/$component/$component.key"
  echo "IOT_BUS__CREDS_PATH=$CERTS/nats/creds/$service.creds"
  echo "IOT_BUS__PUBLISHER=$service"
}

start() {
  local name="$1" bin="$2" component="$3" service="${4:-$3}"
  echo "starting $name"
  env $(common_bus_env "$component" "$service" | xargs) "$bin" > "var/$name.log" 2>&1 &
  echo "  pid=$!"
}

# Service creds last 90 days; renew them on every start.
./target/release/iotctl$EXE nats mint-services

start iot-registry        "./target/release/iot-registry$EXE"        registry
sleep 1
if [[ "${IOT_ALLOW_ANONYMOUS:-}" != "true" ]]; then
  export IOT_OIDC__ISSUER_URL="http://localhost:${IOT_KEYCLOAK_PORT:-8080}/realms/iotathome"
  export IOT_OIDC__AUDIENCE="iot-gateway"
  # Written by tools/lan.sh: the address phones and tablets sign in at.
  lan_host="$(sed -n 's/^IOT_PANEL_HOST=//p' deploy/compose/.env 2>/dev/null || true)"
  if [[ -n "$lan_host" ]]; then
    export IOT_OIDC__PUBLIC_ISSUER_URL="https://$lan_host:8443/realms/iotathome"
  fi
fi
start iot-gateway         "./target/release/iot-gateway$EXE"         gateway

# Plugins (`iotctl plugin install --plugin-dir var/plugins …`) and rules
# (`iotctl rule add --rules-dir var/rules …`) for the dev loop.
export IOT_PLUGIN_DIR="./var/plugins" IOT_RULES_DIR="./var/rules"
export IOT_ROOM_LIGHTS_DIR="./var/room-lights"
export IOT_SCENES_DIR="./var/scenes"
mkdir -p "$IOT_PLUGIN_DIR" "$IOT_RULES_DIR" "$IOT_ROOM_LIGHTS_DIR" "$IOT_SCENES_DIR"
# Lets the host renew plugin creds before they expire.
export IOT_NATS_ACCOUNT_SEED="$CERTS/nats/iot-account.nk"
export IOT_MQTT__HOST="127.0.0.1" IOT_MQTT__PORT="8884"
export IOT_MQTT__TLS__CA="$CERTS/ca/ca.crt"
export IOT_MQTT__TLS__CERT="$CERTS/zigbee-adapter/zigbee-adapter.crt"
export IOT_MQTT__TLS__KEY="$CERTS/zigbee-adapter/zigbee-adapter.key"
start iot-plugin-host     "./target/release/iot-plugin-host$EXE"     zigbee-adapter plugin-host
start iot-automation      "./target/release/iot-automation$EXE"      client automation

echo
echo "logs: var/iot-registry.log, var/iot-gateway.log, var/iot-plugin-host.log, var/iot-automation.log"
echo "gateway http: http://127.0.0.1:8081/healthz"
[[ "${IOT_ALLOW_ANONYMOUS:-}" == "true" ]] ||
  echo "panel login: 'admin' (may change rules, rooms and scenes) or 'user', password IOT_DEV_PASSWORD in $CERTS/keycloak/keycloak.env"
[[ -z "${IOT_OIDC__PUBLIC_ISSUER_URL:-}" ]] || echo "phones and tablets: https://$lan_host:8443"
echo "stop:  bash tools/stop-dev.sh"
