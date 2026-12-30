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
