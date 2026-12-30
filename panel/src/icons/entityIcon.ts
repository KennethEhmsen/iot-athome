import type { IconName } from "./names";

const LOW_BATTERY_PERCENT = 20;

/**
 * Icon for one entity, keyed by the names the adapters publish (see the
 * plugins' `translator.rs`). Without a value, stateful entities get a neutral
 * icon. Returns null when the kit has no fitting icon.
 */
export function entityIcon(key: string, value?: unknown): IconName | null {
  switch (key) {
    case "temperature":
    case "temperature_C":
    case "temperature_F":
      return "temperature";
    case "humidity":
      return "humidity";
    case "wind_speed":
      return "airflow";
    case "illuminance":
      return "light-level";
    case "motion":
    case "occupancy":
    case "presence":
      return "motion";
    case "contact": // zigbee2mqtt: true means the contact is closed
      return value === true ? "door-closed" : value === false ? "door-open" : "contact-sensor";
    case "contact_open": // rtl_433: 1 means open
      return Number(value) === 1
        ? "door-open"
        : Number(value) === 0
          ? "door-closed"
          : "contact-sensor";
    case "opened": // 433 MHz contact that only tells when it opens
      return value === true ? "door-open" : "contact-sensor";
    case "water_leak":
      return "leak";
    case "smoke":
      return "smoke";
    case "tamper":
      return "tamper";
    case "state": // rtl_433 "open"/"closed"; other adapters may reuse the key
      return value === "open" ? "door-open" : value === "closed" ? "door-closed" : null;
    case "switch": // zigbee2mqtt doesn't tell us whether it's a bulb or a plug
      return "light";
    case "battery":
      return typeof value === "number" && value <= LOW_BATTERY_PERCENT ? "battery-low" : "battery";
    case "battery_ok": // rtl_433: 0 means replace the battery
      return value !== undefined && Number(value) === 0 ? "battery-low" : "battery";
    case "linkquality":
    case "link_quality":
      return "wi-fi";
    case "power":
    case "power_W":
      return "energy";
    case "energy":
    case "energy_kWh":
    case "water_consumption":
    case "water_total":
      return "smart-meter";
    default:
      return null;
  }
}

/** Entities that say little about what a device is. */
const SECONDARY = new Set(["battery", "battery_ok", "linkquality", "link_quality"]);

/** Icon for a whole device: its first telling entity, else a generic one. */
export function deviceIcon(
  capabilities: string[],
  values: Record<string, { value: unknown }> = {},
): IconName {
  const icons = [...Object.keys(values).sort(), ...capabilities]
    .filter((key) => !SECONDARY.has(key))
    .map((key) => entityIcon(key, values[key]?.value))
    .filter((icon) => icon !== null);
  // Combined climate sensors read better as a thermometer than a droplet.
  return icons.find((icon) => icon !== "humidity") ?? icons[0] ?? "devices";
}
