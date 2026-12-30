import { useCallback, useEffect, useState } from "react";
import { listDevices, type Device } from "./api/devices";
import { openStream, parseSubject, type StreamEvent, type StreamStatus } from "./api/stream";
import { getAccessToken, OIDC_ENABLED } from "./auth/oidc";

export interface EntityValue {
  value: unknown;
  at: string;
  /** Where it was reported. Settings refer to an entity by this. */
  subject: string;
}

/** The last reported value of each entity. */
export type DeviceValues = Record<string, EntityValue>;
type LiveMap = Record<string, DeviceValues>;

const liveKey = (plugin: string, deviceToken: string) => `${plugin}/${deviceToken}`.toLowerCase();

export const deviceName = (d: Device) => d.label || d.model || d.id;

export const errorText = (e: unknown) => (e instanceof Error ? e.message : String(e));

/** All devices with their live values, kept up to date while mounted. */
export function useLiveDevices() {
  const [devices, setDevices] = useState<Device[]>([]);
  const [error, setError] = useState<string | null>(null);
  const [loading, setLoading] = useState(true);
  const [status, setStatus] = useState<StreamStatus>("connecting");
  const [live, setLive] = useState<LiveMap>({});

  useEffect(() => {
    let alive = true;
    let changed: ReturnType<typeof setTimeout> | undefined;

    const refresh = async () => {
      try {
        const d = await listDevices();
        if (alive) {
          setDevices(d);
          setError(null);
        }
      } catch (e) {
        if (alive) setError(errorText(e));
      }
    };

    refresh().finally(() => {
      if (alive) setLoading(false);
    });

    const onEvent = (evt: Pick<StreamEvent, "subject" | "value" | "at">) => {
      if (!alive) return;
      const parsed = parseSubject(evt.subject);
      if (!parsed || parsed.leaf !== "state") return;
      if (parsed.entity.startsWith("_")) {
        // On connect, one arrives for every device.
        clearTimeout(changed);
        changed = setTimeout(() => void refresh(), 200);
        return;
      }
      if (evt.value === undefined) return;
      const deviceKey = liveKey(parsed.plugin, parsed.deviceId);
      setLive((prev) => ({
        ...prev,
        [deviceKey]: {
          ...(prev[deviceKey] ?? {}),
          [parsed.entity]: { value: evt.value, at: evt.at ?? "", subject: evt.subject },
        },
      }));
    };

    const client = openStream("device.>", OIDC_ENABLED ? getAccessToken : undefined);
    client.onStatus((s) => {
      if (alive) setStatus(s);
    });
    client.onEvent(onEvent);

    return () => {
      alive = false;
      clearTimeout(changed);
      client.close();
    };
  }, []);

  /**
   * Adapters publish under their own device name, which the registry stores as
   * `external_id`; older publishers use the registry id.
   */
  const valuesOf = useCallback(
    (d: Device): DeviceValues | undefined =>
      live[liveKey(d.integration, d.external_id)] ?? live[liveKey(d.integration, d.id)],
    [live],
  );

  /** Show a device as the gateway just returned it. */
  const replaceDevice = (device: Device) =>
    setDevices((all) => all.map((d) => (d.id === device.id ? device : d)));

  return { devices, valuesOf, replaceDevice, loading, error, status };
}
