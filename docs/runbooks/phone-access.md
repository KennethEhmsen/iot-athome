# Runbook: the panel on a phone or tablet

Opens the panel to your home network over HTTPS, behind the login. Not to the internet: do not forward the port in your router. Reasons are in [ADR-0018](../adr/0018-panel-on-the-home-network.md).

Tested with an emulated phone browser. The steps on a real phone are not yet tested.

You need a dev stack that works on the machine itself ([Getting started](../../README.md#getting-started)). Commands are for Git Bash on Windows; Linux is the same without the firewall step.

## 1. Turn it on

```bash
bash tools/lan.sh
bash tools/stop-dev.sh && bash tools/run-dev.sh    # the gateway must learn the new address
```

The script prints the address, `https://<machine>.local:8443`. From then on the usual start commands include HTTPS. Run the script again after a change in `panel/`.

## 2. Let the port through the firewall (Windows)

In PowerShell as administrator:

```powershell
New-NetFirewallRule -DisplayName "IoT-AtHome panel" -Direction Inbound -Protocol TCP -LocalPort 8443 -RemoteAddress LocalSubnet -Profile Private -Action Allow
```

The rule covers private networks only. `Get-NetConnectionProfile` shows whether Windows counts yours as one.

## 3. Trust the certificate (Android)

1. Copy `tools/devcerts/generated/lan/iot-athome-ca.crt` to the phone, for example with Quick Share or a USB cable. The file is not secret, but take it straight from the machine.
2. In Settings, search for **CA certificate**. It is usually under **Security & privacy → More security settings → Encryption & credentials → Install a certificate**.
3. Accept the warning and pick the file.

Android then says that the network may be monitored. It says so for every certificate you add. This one can't be used for that: its key was deleted when it was made.

On an iPhone or iPad: open the file, install the profile in Settings, then turn it on under **General → About → Certificate Trust Settings**.

## 4. Sign in

Open the address in Chrome and sign in as `user` with `IOT_DEV_PASSWORD` from `tools/devcerts/generated/keycloak/keycloak.env`. **Add to Home screen** in Chrome's menu gives it an icon.

## If it doesn't work

| What you see | Do this |
|---|---|
| The address isn't found | The phone can't look up `.local` names (Android 12 or newer can, unless a VPN is in the way). Reserve the machine's IP address in the router, then `bash tools/lan.sh <ip>`, and restart the services. |
| It never loads | Firewall, or a guest Wi-Fi that keeps devices apart. |
| "Your connection is not private" | The certificate isn't installed, or `lan.sh` has made a new one since. |
| You sign in, but the devices don't load | The gateway doesn't know the address: restart it with `run-dev.sh`. |
| "Invalid parameter: redirect_uri" | Run `lan.sh` again; it updates Keycloak. |

## Turn it off

```bash
bash tools/lan.sh --off
bash tools/stop-dev.sh && bash tools/run-dev.sh
```

And in PowerShell as administrator: `Remove-NetFirewallRule -DisplayName "IoT-AtHome panel"`. Remove the certificate from the phone under **Encryption & credentials → User credentials** or **Trusted credentials → User**.
