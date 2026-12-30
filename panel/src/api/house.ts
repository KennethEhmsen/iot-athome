import type { Color } from "./devices";
import { request } from "./client";

export type HouseMode = "home" | "away" | "night";

export interface SceneConfig {
  /** Made from the first name; never changes. */
  id: string;
  name: string;
  icon?: string;
  /** Without one, the scene is for the whole house. */
  room?: string | undefined;
  transition?: string;
  /** Also sets the house mode. */
  house?: HouseMode | undefined;
  /** How each lamp should look, by `<plugin>/<device>`. */
  lights: Record<string, { on?: boolean; brightness?: number; color?: Color }>;
}

export interface Scene {
  config: SceneConfig;
  status: {
    /** The lamps look like it now. */
    active: boolean;
    /** Lamps that didn't answer when it was last started. */
    silent: string[];
  };
}

export interface House {
  mode: HouseMode;
  scenes: Scene[];
  /** The scene that can be undone. */
  undo: string | null;
}

const path = (id: string) => `/scenes/${encodeURIComponent(id)}`;

export const getHouse = () => request<House>("/house");

export const setHouseMode = (mode: HouseMode) =>
  request<House>("/house/mode", { method: "PUT", body: JSON.stringify({ mode }) });

export const startScene = (id: string) => request<House>(`${path(id)}/start`, { method: "POST" });

/** Give the lamps the look they had before the last scene. */
export const undoScene = () => request<House>("/house/undo", { method: "POST" });

/**
 * Save a scene; without an id, a new one. The lamps in `capture` are saved as
 * they look now, instead of `config.lights`.
 */
export const saveScene = (
  { id, ...config }: Omit<SceneConfig, "id" | "lights"> & Partial<SceneConfig>,
  capture: string[],
) =>
  request<Scene>(id ? path(id) : "/scenes", {
    method: id ? "PUT" : "POST",
    body: JSON.stringify({ config, capture }),
  });

export const deleteScene = (id: string) => request<unknown>(path(id), { method: "DELETE" });
