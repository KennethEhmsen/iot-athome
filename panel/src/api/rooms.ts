import { request } from "./client";
import type { Device } from "./devices";

export interface Room {
  /** Made from the first name; never changes. */
  id: string;
  name: string;
  icon: string;
}

/** Spans are written like `30s`, `5m` or `1h30m`. */
export interface RoomLightConfig {
  enabled?: boolean;
  /** Subjects of motion and presence states. */
  occupied_by: string[];
  /** `<plugin>/<device>` */
  lights: string[];
  only_when_dark?: boolean;
  /** Subject of a light sensor's state. */
  lux?: string | undefined;
  dark_below?: number;
  off_after?: string;
  dim_before_off?: string | null;
  manual_hold?: string;
  /** Percent, from a time of day (`HH:MM`) until the next one. */
  levels?: { from: string; brightness: number }[];
}

export interface RoomLightStatus {
  phase: "empty" | "auto" | "dimming" | "manual";
  since: string;
  occupied: boolean;
  /** `null` when nothing can tell. */
  dark: boolean | null;
  light_on: boolean;
  off_at: string | null;
  silent: string[];
}

export interface RoomLight {
  /** `null` for a room without automatic light. */
  config: RoomLightConfig | null;
  /** `null` while it is turned off. */
  status: RoomLightStatus | null;
}

const path = (id: string) => `/rooms/${encodeURIComponent(id)}`;

export async function listRooms(): Promise<Room[]> {
  return (await request<{ rooms: Room[] }>("/rooms")).rooms;
}

export const createRoom = (name: string, icon: string) =>
  request<Room>("/rooms", { method: "POST", body: JSON.stringify({ name, icon }) });

export const updateRoom = ({ id, name, icon }: Room) =>
  request<Room>(path(id), { method: "PUT", body: JSON.stringify({ name, icon }) });

/** Its devices stay. Its automatic light doesn't. */
export const deleteRoom = (id: string) => request<unknown>(path(id), { method: "DELETE" });

export const setDeviceRooms = (deviceId: string, rooms: string[]) =>
  request<Device>(`/devices/${encodeURIComponent(deviceId)}/rooms`, {
    method: "PUT",
    body: JSON.stringify({ rooms }),
  });

export const getRoomLight = (id: string) => request<RoomLight>(`${path(id)}/light`);

export const putRoomLight = (id: string, config: RoomLightConfig) =>
  request<RoomLight>(`${path(id)}/light`, { method: "PUT", body: JSON.stringify(config) });
