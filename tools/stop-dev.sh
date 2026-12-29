#!/usr/bin/env bash
# Stop the background services started by `run-dev.sh`.

set -euo pipefail
if [[ "${OS:-}" == "Windows_NT" ]]; then
  powershell.exe -NoProfile -Command \
    "Get-Process iot-registry,iot-gateway,iot-plugin-host,iot-automation -ErrorAction SilentlyContinue | Stop-Process -Force" \
    2>/dev/null || true
else
  for name in iot-registry iot-gateway iot-plugin-host iot-automation; do
    pkill -x "$name" || true
  done
fi
echo "stopped iot-* services"
