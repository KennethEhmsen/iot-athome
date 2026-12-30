#!/usr/bin/env bash
# IoT-AtHome — dev certificate mint.
#
# Generates a local CA and component certificates for mTLS between
# every dev-time component (NATS, Mosquitto, Envoy/Gateway, Registry, CLI).
#
# WARNING: These certs are for LOCAL DEVELOPMENT ONLY. They have no relation
# to the production signing hierarchy described in ADR-0006. Do not ship
# them. Do not copy them anywhere. The `.gitignore` excludes generated output.
#
# Requirements: openssl >= 1.1.1. This script uses openssl because it's
# universally available; a step-cli variant is welcome later.

set -euo pipefail

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
OUT="${HERE}/generated"
CA_DIR="${OUT}/ca"
DAYS=825         # ~2.25 years — short enough that dev envs regenerate regularly.

mkdir -p "${OUT}" "${CA_DIR}"

log() { printf '\e[1;36m[devcerts]\e[0m %s\n' "$*"; }

# ---------- Root CA ----------

ca_cnf="${CA_DIR}/ca.cnf"
cat > "${ca_cnf}" <<'EOF'
[req]
distinguished_name = req_dn
x509_extensions    = v3_ca
prompt             = no

[req_dn]
C  = XX
O  = IoT-AtHome-Dev
CN = IoT-AtHome Dev Root CA

[v3_ca]
basicConstraints = critical, CA:true
keyUsage         = critical, digitalSignature, cRLSign, keyCertSign
subjectKeyIdentifier = hash
EOF

if [[ ! -f "${CA_DIR}/ca.crt" ]]; then
  log "Creating local dev CA"
  openssl genrsa -out "${CA_DIR}/ca.key" 4096
  openssl req -x509 -new -nodes \
    -key "${CA_DIR}/ca.key" \
    -sha256 -days 1825 \
    -config "${ca_cnf}" \
    -out "${CA_DIR}/ca.crt"
  chmod 600 "${CA_DIR}/ca.key"
else
  log "Dev CA already exists at ${CA_DIR}/ca.crt"
fi

# ---------- Component cert minter ----------

mint_component() {
  local name="$1"
  local cn="$2"
  shift 2
  local sans=("$@")

  local dir="${OUT}/${name}"
  mkdir -p "${dir}"

  local key="${dir}/${name}.key"
  local csr="${dir}/${name}.csr"
  local crt="${dir}/${name}.crt"
  local cnf="${dir}/${name}.cnf"

  if [[ -f "${crt}" ]]; then
    log "  ${name}: already exists"
    return
  fi

  log "  ${name}: generating"

  {
    echo "[req]"
    echo "distinguished_name = req_dn"
    echo "req_extensions     = v3_req"
    echo "prompt             = no"
    echo
    echo "[req_dn]"
    echo "C  = XX"
    echo "O  = IoT-AtHome-Dev"
    echo "CN = ${cn}"
    echo
    echo "[v3_req]"
    echo "keyUsage         = critical, digitalSignature, keyEncipherment"
    echo "extendedKeyUsage = serverAuth, clientAuth"
    echo "subjectAltName   = @alt_names"
    echo
    echo "[alt_names]"
    local i=1
    for san in "${sans[@]}"; do
      if [[ "${san}" == IP:* ]]; then
        echo "IP.${i} = ${san#IP:}"
      else
        echo "DNS.${i} = ${san#DNS:}"
      fi
      i=$((i+1))
    done
  } > "${cnf}"

  openssl genrsa -out "${key}" 2048
  openssl req -new -key "${key}" -out "${csr}" -config "${cnf}"
  openssl x509 -req -in "${csr}" \
    -CA "${CA_DIR}/ca.crt" -CAkey "${CA_DIR}/ca.key" -CAcreateserial \
    -out "${crt}" -days "${DAYS}" -sha256 \
    -extensions v3_req -extfile "${cnf}"
  chmod 600 "${key}"
}

# ---------- Components ----------
#
# Keep this list aligned with deploy/compose/dev-stack.yml service hostnames.

log "Minting component certs"

mint_component nats           "nats.iot.local"      DNS:nats.iot.local      DNS:localhost IP:127.0.0.1
mint_component mosquitto      "mosquitto.iot.local" DNS:mosquitto.iot.local DNS:localhost IP:127.0.0.1
mint_component gateway        "gateway.iot.local"   DNS:gateway.iot.local   DNS:localhost IP:127.0.0.1
mint_component registry       "registry.iot.local"  DNS:registry.iot.local  DNS:localhost IP:127.0.0.1
mint_component envoy          "envoy.iot.local"     DNS:envoy.iot.local     DNS:localhost IP:127.0.0.1
mint_component panel          "panel.iot.local"     DNS:panel.iot.local     DNS:localhost IP:127.0.0.1

# Adapter identities — one per plugin. Mosquitto's mTLS listener reads the
# CN as the MQTT username (via use_identity_as_username true), so each
# adapter has its own cert.
mint_component zigbee-adapter "zigbee-adapter"      DNS:zigbee-adapter      DNS:localhost

# Zigbee2MQTT itself, which runs next to the stack and needs its own MQTT
# login (docs/runbooks/zigbee-sonoff.md).
mint_component zigbee2mqtt    "zigbee2mqtt"         DNS:zigbee2mqtt         DNS:localhost

# rtl_433 (433 MHz sensors), which also runs outside this repo.
mint_component rtl433         "rtl433"              DNS:rtl433              DNS:localhost

# Client cert used by `iotctl` and by the panel's device identity during dev.
mint_component client         "dev-client"          DNS:dev-client          DNS:localhost

# ---------- Keycloak passwords ----------
#
# One for Keycloak's own admin, one shared by the panel users the dev realm
# seeds. Keycloak reads them only when it first creates the accounts, so an
# existing file is kept.

KC_ENV="${OUT}/keycloak/keycloak.env"
if [[ ! -f "${KC_ENV}" ]]; then
  log "Generating Keycloak passwords"
  mkdir -p "${OUT}/keycloak"
  # The prefix satisfies the realm's password policy.
  {
    echo "KC_BOOTSTRAP_ADMIN_PASSWORD=Iot1-$(openssl rand -hex 12)"
    echo "IOT_DEV_PASSWORD=Iot1-$(openssl rand -hex 12)"
  } > "${KC_ENV}"
  chmod 600 "${KC_ENV}"
else
  log "  Keycloak passwords already exist at ${KC_ENV}"
fi

# ---------- NATS decentralized-auth trust root ----------
#
# Mints the operator + account keys the broker trusts, then one creds file
# per service. Per-plugin creds are minted later, by `iotctl plugin
# install`, against the account seed produced here.
#
# The trust root is kept across runs; pass `--force-nats` to regenerate it
# (DESTRUCTIVE — invalidates every creds file minted under the previous
# account key). Service creds last 90 days and are renewed on every run.

NATS_TRUST_DIR="${OUT}/nats"
mkdir -p "${NATS_TRUST_DIR}"

# Build iotctl on demand if it isn't already on PATH. The build stays
# cached across invocations so this is a one-time cost.
IOTCTL="${IOTCTL:-iotctl}"
if ! command -v "${IOTCTL}" >/dev/null 2>&1; then
  log "  iotctl not on PATH — falling back to 'cargo run -p iot-cli --bin iotctl --quiet'"
  IOTCTL="cargo run -p iot-cli --bin iotctl --quiet --"
fi

# A trust root without operator.jwt predates the fix that made the broker
# able to load it. No broker ever accepted its creds, so replacing it
# loses nothing.
if [[ ! -f "${NATS_TRUST_DIR}/operator.jwt" || "${1:-}" == "--force-nats" ]]; then
  log "Bootstrapping NATS operator + account trust root"
  ${IOTCTL} nats bootstrap --out "${NATS_TRUST_DIR}" --force --account-name IOT
else
  log "  NATS trust root already exists at ${NATS_TRUST_DIR}/operator.jwt"
fi

log "Minting NATS service creds"
${IOTCTL} nats mint-services --dir "${NATS_TRUST_DIR}"

log "Done. Certs in ${OUT}/"
log "Add '${OUT}/ca/ca.crt' to your OS trust store for a friction-free dev loop."
log "Panel login: user 'user', password IOT_DEV_PASSWORD in ${KC_ENV}"
log "NATS account seed: ${NATS_TRUST_DIR}/iot-account.nk"
log "  → export IOT_NATS_ACCOUNT_SEED=${NATS_TRUST_DIR}/iot-account.nk"
log "    before 'iotctl plugin install' to mint per-plugin user JWTs."
