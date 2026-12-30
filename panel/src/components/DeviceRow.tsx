import { Link } from "react-router-dom";
import type { Color, Device } from "../api/devices";
import { Icon } from "../icons/Icon";
import { deviceIcon, entityIcon } from "../icons/entityIcon";
import { deviceName, type DeviceValues } from "../live";
import { LightControls } from "./LightControls";
import { SwitchToggle } from "./SwitchToggle";

function asColor(value: unknown): Color | undefined {
  const c = value as Partial<Color> | null | undefined;
  return typeof c?.hue === "number" && typeof c.saturation === "number"
    ? { hue: c.hue, saturation: c.saturation }
    : undefined;
}

/** A device with its live values and controls, as a list item. */
export function DeviceRow({
  device,
  values,
  online,
}: {
  device: Device;
  values: DeviceValues | undefined;
  /** Whether the stream is open; without it a switch can't confirm anything. */
  online: boolean;
}) {
  const name = deviceName(device);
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
