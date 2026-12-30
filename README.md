![IoT-AtHome](docs/brand/banner-1280x320.png)

# IoT-AtHome

A protocol-agnostic, ML-enhanced, voice-enabled home automation platform with a hardened plugin runtime. Local-first. Security before anything.

> **Status: pre-1.0, developer preview.** The bus, device registry, gateway, rule engine and WASM plugin host run, and a command travels from voice or a rule to a Zigbee bulb. So far that is tested with a simulated bulb only. See [docs/STATUS.md](docs/STATUS.md) for what works and what doesn't.

## What this is

The aim, with what exists today:

- **Every home protocol behind a plugin boundary.** Zigbee (through Zigbee2MQTT) and 433 MHz (through rtl_433) work. Matter is a scaffold ([plan](docs/MATTER-PLAN.md), which starts with WiZ). Z-Wave, BLE, KNX and the rest are planned.
- **Capability-sandboxed plugins.** WASM components that can only reach the topics, subjects and hosts their manifest lists. Signature checked at install.
- **Local automation.** Rooms that light themselves, scenes and rules, set up in the panel. Rules are YAML files with CEL conditions underneath.
- **Local voice.** Wake word, speech-to-text and speech output run on the machine. Microphone, speech-to-text and wake phrase are behind build features.
- **Web panel** with live device state and history.
- **Planned:** ML-based anomaly detection and energy disaggregation, a dedicated wall panel, and reference hardware for water, power and heating meters.

Read the full design: **[docs/IoT-AtHome-Design.docx](docs/IoT-AtHome-Design.docx)**.

## Repo layout

```
iot-athome/
├── Cargo.toml              # Rust workspace
├── flake.nix               # Nix dev shell (everything pinned)
├── justfile                # Canonical task runner
├── rust-toolchain.toml     # Pinned Rust
├── .github/workflows/      # CI
├── crates/                 # Rust services + libraries
├── plugins/                # First-party plugins (WASM)
├── panel/                  # Web panel (React/TS/Vite)
├── schemas/                # Protobuf + plugin manifest JSON Schema
├── examples/rules/         # Example automation rules
├── deploy/compose/         # Dev infra (NATS, Mosquitto, Envoy, Keycloak, OTel)
├── deploy/zigbee2mqtt/     # Example Zigbee2MQTT configuration
├── tools/                  # Dev tooling (cert mint, run/stop, CI helpers)
└── docs/
    ├── STATUS.md                   # What works today
    ├── IoT-AtHome-Design.docx      # Design
    ├── adr/                        # Architecture Decision Records
    └── runbooks/                   # Step-by-step guides
```

## Getting started

You need Docker, OpenSSL and Rust (`rust-toolchain.toml` picks the version). `nix develop` gives you all the tools on Linux and macOS. On Windows, use Git Bash.

```bash
# 1) Mint the local CA, certificates and NATS creds (DEV ONLY, ADR-0006).
./tools/devcerts/mint.sh            # or: just certs

# 2) Start NATS, Mosquitto, Keycloak, Envoy and the observability stack.
docker compose -f deploy/compose/dev-stack.yml up -d      # or: just dev

# 3) Check that the bus accepts you.
cargo run -p iot-cli --bin iotctl -- ping

# 4) Build and start the services. Logs land in var/.
cargo build --release
bash tools/run-dev.sh               # stop with tools/stop-dev.sh

# 5) Panel, in another terminal.
pnpm -C panel install && pnpm -C panel dev
```

Open <http://127.0.0.1:5173> and sign in as `user` with the `IOT_DEV_PASSWORD` from `tools/devcerts/generated/keycloak/keycloak.env`. Change it under <http://localhost:8080/realms/iotathome/account>.

On Windows, once the steps above have been done, `powershell -ExecutionPolicy Bypass -File tools/iot-athome.ps1 install` puts "Start IoT-AtHome" and "Stop IoT-AtHome" on the desktop and in the Start menu. Start runs steps 2, 4 and 5 without rebuilding, with only the containers the panel needs, and opens the panel.

Grafana is at <http://localhost:3001> (admin/admin), Keycloak at <http://localhost:8080> (admin, `KC_BOOTSTRAP_ADMIN_PASSWORD` in the same file). If port 8080 is taken, [use another one](deploy/compose/keycloak/README.md#if-port-8080-is-taken).

NATS creds last 90 days. `run-dev.sh` renews the services' at every start and the plugin host renews the plugins' while it runs.

**On your phone:** [open the panel from the home network](docs/runbooks/phone-access.md) over HTTPS.

**Next:** [connect a real Zigbee bulb](docs/runbooks/zigbee-sonoff.md) with a Sonoff ZBDongle-E.

To run the CI checks locally, see [docs/LOCAL-CI.md](docs/LOCAL-CI.md).

## Decisions, documented

Every load-bearing choice is an ADR in [docs/adr/](docs/adr/):

| # | Decision |
|---|----------|
| [0001](docs/adr/0001-record-architecture-decisions.md) | Record architecture decisions |
| [0002](docs/adr/0002-async-runtime-tokio.md) | Async runtime — Tokio |
| [0003](docs/adr/0003-plugin-abi-wasm-component-model.md) | Plugin ABI — WASM Component Model + WIT |
| [0004](docs/adr/0004-nats-subject-taxonomy.md) | NATS subject taxonomy |
| [0005](docs/adr/0005-canonical-device-schema-versioning.md) | Canonical device schema versioning |
| [0006](docs/adr/0006-signing-key-management.md) | Signing key management |
| [0007](docs/adr/0007-database-migrations-forward-only.md) | Database migrations — forward-only |
| [0008](docs/adr/0008-error-handling.md) | Error handling |
| [0009](docs/adr/0009-logging-and-tracing.md) | Logging and tracing |
| [0010](docs/adr/0010-config-format-and-layering.md) | Config format and layering |
| [0011](docs/adr/0011-dev-bus-auth.md) | Dev-mode bus auth (superseded by 0016) |
| [0012](docs/adr/0012-plugin-binding-layer.md) | Plugin binding layer |
| [0013](docs/adr/0013-zigbee2mqtt-wasm-migration.md) | Zigbee2MQTT adapter as a WASM plugin |
| [0014](docs/adr/0014-matter-integration-architecture.md) | Matter integration architecture |
| [0015](docs/adr/0015-voice-pipeline-architecture.md) | Voice pipeline architecture |
| [0016](docs/adr/0016-nats-service-credentials.md) | NATS credentials for services and plugins |
| [0017](docs/adr/0017-panel-login.md) | Login for the panel and gateway |
| [0018](docs/adr/0018-panel-on-the-home-network.md) | The panel on the home network |

## Milestones

M1 to M5b are released (`v0.6.0-m5b` is the latest tag). M6, hardening towards `v1.0.0`, is in progress: [docs/M6-PLAN.md](docs/M6-PLAN.md).

## Contributing

Before you write code:

1. Read the design doc — it's the contract.
2. Read the ADRs — they pre-answer most "why" questions.
3. Changes that touch schemas, plugin ABI, signing, or auth **require a new ADR in the same PR**.

## License

Apache-2.0 OR MIT — dual-licensed.
