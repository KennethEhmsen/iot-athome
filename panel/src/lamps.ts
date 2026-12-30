import type { Device } from "./api/devices";
import { deviceName, type DeviceValues } from "./live";

/** Integrations whose lights take a combined on, brightness and fade command. */
const LIGHT_INTEGRATIONS = ["zigbee2mqtt"];

/** Something that scenes and automatic light can turn on and off. */
export interface Lamp {
  /** `<plugin>/<device>`, as settings name it. */
  ref: string;
  deviceId: string;
  label: string;
  on: boolean;
  /** A bulb. Without it, it may be a plug with anything in it. */
  dims: boolean;
}

/** The lamps among `devices`. A lamp shows up once it has reported. */
export function lampsIn(
  devices: Device[],
  valuesOf: (d: Device) => DeviceValues | undefined,
): Lamp[] {
  return devices.flatMap((d) => {
    const values = valuesOf(d);
    const state = values?.switch;
    if (typeof state?.value !== "boolean" || !LIGHT_INTEGRATIONS.includes(d.integration)) return [];
    return {
      ref: state.subject.split(".").slice(1, 3).join("/"),
      deviceId: d.id,
      label: deviceName(d),
      on: state.value,
      dims: typeof values?.brightness?.value === "number",
    };
  });
}
