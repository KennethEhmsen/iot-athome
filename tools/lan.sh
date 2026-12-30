#!/usr/bin/env bash
# Open the panel to phones and tablets on the home network, over HTTPS and
# behind the login. Guide: docs/runbooks/phone-access.md, reasons: ADR-0018.
#
# Usage:
#   bash tools/lan.sh [host]            # host: default <this machine>.local
#   bash tools/lan.sh [host] --new-cert # replace the certificate
#   bash tools/lan.sh --off             # this machine only again
#
# Needs the certificates from tools/devcerts/mint.sh. Run it again after a
# change in panel/. Restart the gateway (tools/run-dev.sh) after the first run
# and whenever the host changes.

set -euo pipefail
cd "$(dirname "$0")/.."

ENV_FILE="deploy/compose/.env"
COMPOSE=(docker compose -f deploy/compose/dev-stack.yml)
ENVOY_DIR="tools/devcerts/generated/envoy"
CA="tools/devcerts/generated/lan/iot-athome-ca.crt"
DAYS=825

log() { printf '\e[1;36m[lan]\e[0m %s\n' "$*"; }
die() { printf '\e[1;31m[lan]\e[0m %s\n' "$*" >&2; exit 1; }

host="" off="" new_cert=""
for arg in "$@"; do
  case "$arg" in
    --off) off=1 ;;
    --new-cert) new_cert=1 ;;
    -*) die "unknown option: $arg" ;;
    *) host="$arg" ;;
  esac
done

# Compose reads this file by itself. Lines that are not ours are kept.
write_env() {
  local rest
  rest="$(grep -vE '^(COMPOSE_PROFILES|IOT_LAN_BIND|IOT_PANEL_HOST)=' "$ENV_FILE" 2>/dev/null || true)"
  { [[ -z "$rest" ]] || printf '%s\n' "$rest"; [[ $# -eq 0 ]] || printf '%s\n' "$@"; } > "$ENV_FILE.new"
  mv "$ENV_FILE.new" "$ENV_FILE"
}

if [[ -n "$off" ]]; then
  "${COMPOSE[@]}" --profile lan rm --stop --force panel
  write_env
  "${COMPOSE[@]}" up -d envoy
  log "Off. The panel answers on this machine only. Restart the gateway to finish."
  exit 0
fi

[[ -f tools/devcerts/generated/keycloak/keycloak.env ]] || die "run tools/devcerts/mint.sh first"

short="$(hostname | tr '[:upper:]' '[:lower:]')"
short="${short%%.*}"
host="$(printf '%s' "${host:-$short.local}" | tr '[:upper:]' '[:lower:]')"
[[ "$host" =~ ^[a-z0-9]([a-z0-9.-]*[a-z0-9])?$ ]] || die "not a host name or IPv4 address: $host"

lan_ips() {
  if [[ "${OS:-}" == "Windows_NT" ]]; then
    powershell.exe -NoProfile -Command \
      "(Get-NetIPConfiguration | Where-Object { \$_.IPv4DefaultGateway }).IPv4Address.IPAddress" | tr -d '\r'
  else
    hostname -I | tr ' ' '\n' | grep -E '^[0-9.]+$' || true
  fi
}

# ---------- Certificate ----------
#
# A phone that trusts a CA trusts everything the CA signs. So this CA signs one
# certificate and its key is then thrown away.

is_ip() { [[ "$1" =~ ^[0-9.]+$ ]]; }

cert_covers_host() {
  [[ -f "$CA" && -f "$ENVOY_DIR/envoy.crt" ]] || return 1
  openssl verify -CAfile "$CA" "$ENVOY_DIR/envoy.crt" >/dev/null 2>&1 || return 1
  openssl x509 -in "$ENVOY_DIR/envoy.crt" -noout -checkend $((30 * 86400)) >/dev/null || return 1
  local check=-checkhost
  if is_ip "$host"; then check=-checkip; fi
  openssl x509 -in "$ENVOY_DIR/envoy.crt" -noout "$check" "$host" | grep -q "does match"
}

mint_cert() {
  local tmp name i=0
  tmp="$(mktemp -d)"
  trap "rm -rf '$tmp'" EXIT
  {
    printf '%s\n' "[req]" "distinguished_name = dn" "prompt = no" \
      "[dn]" "O = IoT-AtHome" "CN = IoT-AtHome home network" \
      "[ca]" "basicConstraints = critical, CA:true, pathlen:0" \
      "keyUsage = critical, keyCertSign" "subjectKeyIdentifier = hash" \
      "[leaf]" "basicConstraints = critical, CA:false" \
      "keyUsage = critical, digitalSignature, keyEncipherment" \
      "extendedKeyUsage = serverAuth" "subjectAltName = @names" "[names]"
    for name in $(printf '%s\n' "$host" "$short.local" "$short" localhost 127.0.0.1 $(lan_ips) | sort -u); do
      i=$((i + 1))
      if is_ip "$name"; then echo "IP.$i = $name"; else echo "DNS.$i = $name"; fi
    done
  } > "$tmp/cnf"
  openssl req -x509 -newkey rsa:3072 -nodes -keyout "$tmp/ca.key" -out "$tmp/ca.crt" \
    -days "$DAYS" -sha256 -config "$tmp/cnf" -extensions ca 2>/dev/null
  openssl req -new -newkey rsa:2048 -nodes -keyout "$tmp/leaf.key" -out "$tmp/leaf.csr" \
    -config "$tmp/cnf" 2>/dev/null
  openssl x509 -req -in "$tmp/leaf.csr" -CA "$tmp/ca.crt" -CAkey "$tmp/ca.key" \
    -set_serial "0x$(openssl rand -hex 16)" -days "$DAYS" -sha256 \
    -extfile "$tmp/cnf" -extensions leaf -out "$tmp/leaf.crt" 2>/dev/null
  rm "$tmp/ca.key"
  mkdir -p "$(dirname "$CA")" "$ENVOY_DIR"
  cp "$tmp/ca.crt" "$CA"
  cp "$tmp/leaf.crt" "$ENVOY_DIR/envoy.crt"
  cp "$tmp/leaf.key" "$ENVOY_DIR/envoy.key"
  chmod 600 "$ENVOY_DIR/envoy.key"
}

fresh_cert=""
if [[ -z "$new_cert" ]] && cert_covers_host; then
  log "Certificate for $host is still good"
else
  log "Making a certificate for $host"
  mint_cert
  fresh_cert=1
fi

# ---------- Panel and stack ----------

log "Building the panel"
if command -v pnpm >/dev/null 2>&1; then PNPM=(pnpm); else PNPM=(corepack pnpm); fi
"${PNPM[@]}" -C panel install --frozen-lockfile
"${PNPM[@]}" -C panel build

log "Starting HTTPS"
write_env "COMPOSE_PROFILES=lan" "IOT_LAN_BIND=0.0.0.0" "IOT_PANEL_HOST=$host"
"${COMPOSE[@]}" up -d keycloak envoy panel
# Neither notices a replaced file: Envoy reads its certificate once, and a
# rebuilt dist/ is a new folder.
"${COMPOSE[@]}" restart envoy panel

# A Keycloak from before ADR-0018 doesn't know that the panel can live on its
# own address. New ones get it from the realm file.
log "Allowing the login at the new address"
"${COMPOSE[@]}" exec -T keycloak bash -s <<'KEYCLOAK' || die "could not update Keycloak; see: docker logs iot-keycloak"
set -e
kc() { /opt/keycloak/bin/kcadm.sh "$@" --config /tmp/lan-kcadm.config; }
trap 'rm -f /tmp/lan-kcadm.config' EXIT
for try in $(seq 30); do
  if err="$(kc config credentials --server http://localhost:8080 --realm master \
    --user "$KC_BOOTSTRAP_ADMIN_USERNAME" --password "$KC_BOOTSTRAP_ADMIN_PASSWORD" 2>&1)"; then break; fi
  [[ $try -lt 30 ]] || { echo "$err" >&2; exit 1; }
  sleep 2
done
id="$(kc get clients -r iotathome -q clientId=iot-panel --fields id --format csv --noquotes)"
if ! kc get "clients/$id" -r iotathome --fields redirectUris | grep -q '"/\*"'; then
  kc update "clients/$id" -r iotathome -s 'rootUrl=${authBaseUrl}' -s 'redirectUris+=/*'
fi
KEYCLOAK

log "Ready: https://$host:8443 (restart the gateway if this is the first run or a new host)"
if [[ -n "$fresh_cert" ]]; then
  log "Install $CA on each phone; replace the old one if there is one."
fi
log "First time? docs/runbooks/phone-access.md has the firewall and phone steps."
