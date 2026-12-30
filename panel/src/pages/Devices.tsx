import { useEffect, useState } from "react";
import { Link } from "react-router-dom";
import { listDevices, type Color, type Device } from "../api/devices";
import { openStream, parseSubject, type StreamClient, type StreamStatus } from "../api/stream";
import { LightControls } from "../components/LightControls";
import { SwitchToggle } from "../components/SwitchToggle";
import { Icon } from "../icons/Icon";
import { deviceIcon, entityIcon } from "../icons/entityIcon";
import { getAccessToken, OIDC_ENABLED } from "../auth/oidc";

interface EntityValue {
  value: unknown;
  at: string;
}

type LiveMap = Record<string, Record<string, EntityValue>>;

const liveKey = (plugin: string, deviceToken: string) => `${plugin}/${deviceToken}`.toLowerCase();

/**
 * Adapters publish under their own device name, which the registry stores as
 * `external_id`; older publishers use the registry id.
 */
function liveValues(live: LiveMap, d: Device) {
  return live[liveKey(d.integration, d.external_id)] ?? live[liveKey(d.integration, d.id)];
}

function asColor(value: unknown): Color | undefined {
  const c = value as Partial<Color> | null | undefined;
  return typeof c?.hue === "number" && typeof c.saturation === "number"
    ? { hue: c.hue, saturation: c.saturation }
    : undefined;
}

export default function Devices() {
  const [devices, setDevices] = useState<Device[]>([]);
  const [error, setError] = useState<string | null>(null);
  const [loading, setLoading] = useState(true);
  const [status, setStatus] = useState<StreamStatus>("connecting");
  const [live, setLive] = useState<LiveMap>({});

  useEffect(() => {
    let alive = true;
    let client: StreamClient | undefined;

    const refresh = async () => {
      try {
        const d = await listDevices();
        if (alive) {
          setDevices(d);
          setError(null);
        }
      } catch (e) {
        if (alive) setError(e instanceof Error ? e.message : String(e));
      }
    };

    refresh().finally(() => {
      if (alive) setLoading(false);
    });

    const onEvent = (evt: { subject: string; value?: unknown; at?: string }) => {
      if (!alive) return;
      const parsed = parseSubject(evt.subject);
      if (!parsed || parsed.leaf !== "state") return;
      if (parsed.entity.startsWith("_")) {
        void refresh();
        return;
      }
      if (evt.value === undefined) return;
      const deviceKey = liveKey(parsed.plugin, parsed.deviceId);
      setLive((prev) => ({
        ...prev,
        [deviceKey]: {
          ...(prev[deviceKey] ?? {}),
          [parsed.entity]: { value: evt.value, at: evt.at ?? "" },
        },
      }));
    };

    (async () => {
      const token = OIDC_ENABLED ? await getAccessToken() : null;
      if (!alive) return;
      client = openStream("device.>", token);
      client.onStatus((s) => {
        if (alive) setStatus(s);
      });
      client.onEvent(onEvent);
    })();

    return () => {
      alive = false;
      client?.close();
    };
  }, []);

  return (
    <section className="space-y-4">
      <div className="flex items-center justify-between">
        <h2 className="text-2xl font-semibold">Devices</h2>
        <StatusBadge status={status} />
      </div>
      {loading && <p className="text-white/60">Loading&hellip;</p>}
      {error && (
        <p className="text-amber-400 text-sm">
          Gateway unreachable ({error}). Bring up the stack with <code>just dev</code> and the
          registry + gateway binaries.
        </p>
      )}
      {!loading && !error && devices.length === 0 && (
        <p className="text-white/60">
          No devices yet. Pair one via a running adapter (e.g.{" "}
          <code>mosquitto_pub zigbee2mqtt/&lt;name&gt;</code>).
        </p>
      )}
      <ul className="space-y-2">
        {devices.map((d) => (
          <DeviceRow
            key={d.id}
            device={d}
            values={liveValues(live, d)}
            online={status === "open"}
          />
        ))}
      </ul>
    </section>
  );
}

function DeviceRow({
  device,
  values,
  online,
}: {
  device: Device;
  values: Record<string, EntityValue> | undefined;
  /** Whether the stream is open; without it a switch can't confirm anything. */
  online: boolean;
}) {
  const name = device.label || device.model || device.id;
  const switchValue = values?.switch?.value;
  const hasSwitch = typeof switchValue === "boolean";
  const brightnessValue = values?.brightness?.value;
  // Without a switch it isn't a light, and nothing says whether it's on.
  const brightness = hasSwitch && typeof brightnessValue === "number" ? brightnessValue : undefined;
  const color = hasSwitch ? asColor(values?.color?.value) : undefined;
  const controlled = new Set([
    hasSwitch && "switch",
    brightness !== undefined && "brightness",
    color && "color",
  ]);
  const entries = Object.entries(values ?? {})
    .filter(([key]) => !controlled.has(key))
    .sort(([a], [b]) => a.localeCompare(b));
  return (
    <li className="rounded-lg bg-white/5 border border-white/10 p-3 space-y-2">
      <div className="flex items-center gap-3">
        <Icon name={deviceIcon(device.capabilities, values)} className="h-6 w-6 shrink-0" />
        <span className="hidden sm:inline text-xs text-white/40 font-mono">
          {device.id.slice(0, 8)}
        </span>
        <span className="font-medium">{name}</span>
        <Link
          to={`/devices/${device.id}/history`}
          className="text-xs text-white/50 hover:text-white/90 underline-offset-2 hover:underline"
          title="Open history chart"
        >
          history
        </Link>
        <span className={`ml-auto text-xs text-white/40 ${hasSwitch ? "hidden sm:inline" : ""}`}>
          {device.integration}
        </span>
        {hasSwitch && (
          <SwitchToggle deviceId={device.id} name={name} on={switchValue} disabled={!online} />
        )}
      </div>
      {(brightness !== undefined || color) && (
        <LightControls
          deviceId={device.id}
          name={name}
          brightness={brightness}
          color={color}
          // Bulbs ignore a colour sent while they are off.
          disabled={!online || !switchValue}
        />
      )}
      {entries.length > 0 && (
        <ul className="flex flex-wrap gap-2 pt-1">
          {entries.map(([key, v]) => {
            const icon = entityIcon(key, v.value);
            return (
              <li
                key={key}
                className="inline-flex items-center gap-1 text-xs bg-emerald-500/10 border border-emerald-500/30 rounded px-2 py-0.5"
                title={v.at}
              >
                {icon && <Icon name={icon} className="h-4 w-4" />}
                <span>
                  <span className="text-emerald-400">{key}</span>
                  <span className="text-white/70">: {formatValue(v.value)}</span>
                </span>
              </li>
            );
          })}
        </ul>
      )}
      {device.capabilities.length > 0 && !values && (
        <ul className="flex flex-wrap gap-1 pt-1">
          {device.capabilities.map((c) => (
            <li
              key={c}
              className="text-[10px] bg-white/5 border border-white/10 rounded px-1.5 py-0.5 text-white/50"
            >
              {c}
            </li>
          ))}
        </ul>
      )}
    </li>
  );
}

const formatValue = (v: unknown) =>
  typeof v === "object" && v !== null ? JSON.stringify(v) : String(v);

function StatusBadge({ status }: { status: StreamStatus }) {
  const classes: Record<StreamStatus, string> = {
    open: "bg-emerald-500/20 text-emerald-300 border-emerald-500/30",
    connecting: "bg-amber-500/20 text-amber-300 border-amber-500/30",
    closed: "bg-rose-500/20 text-rose-300 border-rose-500/30",
  };
  return (
    <span
      className={`text-xs border rounded px-2 py-0.5 font-mono ${classes[status]}`}
      aria-label={`stream ${status}`}
    >
      {status}
    </span>
  );
}
