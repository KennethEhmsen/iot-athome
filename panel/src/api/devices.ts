import { request } from "./client";

export interface Device {
  id: string;
  integration: string;
  external_id: string;
  manufacturer: string;
  model: string;
  label: string;
  rooms: string[];
  capabilities: string[];
  trust_level: "discovered" | "user_added" | "verified";
  last_seen: string;
}

interface ListDevicesResponse {
  devices: Device[];
}

export async function listDevices(): Promise<Device[]> {
  const r = await request<ListDevicesResponse>("/devices");
  return r.devices;
}

export async function getDevice(id: string): Promise<Device> {
  return request<Device>(`/devices/${encodeURIComponent(id)}`);
}

/** Hue 0-360, saturation 0-100. How bright it is, is a separate value. */
export interface Color {
  hue: number;
  saturation: number;
}

/** Entities that can be set to a value. `brightness` is percent, 1-100. */
export interface SettableValues {
  brightness: number;
  color: Color;
}

/**
 * Ask a device to switch on or off. Resolves when the command is sent; the
 * device confirms by reporting a new state on the stream.
 */
export async function sendSwitchCommand(id: string, on: boolean): Promise<void> {
  await request<void>(`/devices/${encodeURIComponent(id)}/commands`, {
    method: "POST",
    body: JSON.stringify({ entity: "switch", action: on ? "on" : "off" }),
  });
}

/** Ask a light to change brightness or colour. Resolves like a switch command. */
export async function sendValueCommand<E extends keyof SettableValues>(
  id: string,
  entity: E,
  value: SettableValues[E],
): Promise<void> {
  await request<void>(`/devices/${encodeURIComponent(id)}/commands`, {
    method: "POST",
    body: JSON.stringify({ entity, action: "set_value", value }),
  });
}
