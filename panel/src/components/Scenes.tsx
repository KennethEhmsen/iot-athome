import { useState } from "react";
import {
  deleteScene,
  saveScene,
  startScene,
  undoScene,
  type House,
  type HouseMode,
  type Scene,
} from "../api/house";
import { Icon } from "../icons/Icon";
import type { IconName } from "../icons/names";
import type { Lamp } from "../lamps";
import { errorText } from "../live";
import { MODES } from "../modes";
import { button, card, field, quietButton } from "./styles";

type Act = (action: () => Promise<House>) => Promise<void>;

/** Buttons that start scenes. The pressed one is how the lamps look now. */
export function SceneButtons({
  scenes,
  undo,
  lamps,
  act,
}: {
  scenes: Scene[];
  /** The scene that can be undone, if any. */
  undo: string | null;
  /** For the names of lamps that don't answer. */
  lamps: Lamp[];
  act: Act;
}) {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const run = async (action: () => Promise<House>) => {
    setBusy(true);
    setError(null);
    try {
      await act(action);
    } catch (e) {
      setError(errorText(e));
    } finally {
      setBusy(false);
    }
  };
  const undoable = scenes.find((s) => s.config.id === undo);
  const silent = [...new Set(scenes.flatMap((s) => s.status.silent))].map(
    (ref) => lamps.find((l) => l.ref === ref)?.label ?? ref,
  );

  return (
    <div className="space-y-2">
      <div className="grid grid-cols-2 gap-2 sm:grid-cols-3">
        {scenes.map(({ config, status }) => (
          <button
            key={config.id}
            type="button"
            aria-pressed={status.active}
            disabled={busy}
            onClick={() => void run(() => startScene(config.id))}
            className={`flex min-h-14 items-center gap-2 rounded-xl border px-3 text-left font-medium disabled:opacity-60 ${
              status.active
                ? "border-emerald-500 bg-emerald-700"
                : "border-white/20 bg-white/5 hover:bg-white/10"
            }`}
          >
            <Icon name={(config.icon || "light") as IconName} className="h-6 w-6 shrink-0" />
            <span className="min-w-0 break-words">{config.name}</span>
          </button>
        ))}
      </div>
      {undoable && (
        <button
          type="button"
          className={quietButton}
          disabled={busy}
          onClick={() => void run(undoScene)}
        >
          Undo {undoable.config.name}
        </button>
      )}
      <p role="status" className="text-sm text-amber-400 empty:hidden">
        {error ?? (silent.length > 0 && `No answer from ${silent.join(", ")}.`)}
      </p>
    </div>
  );
}

const SCENE_ICONS: [IconName, string][] = [
  ["light", "Light"],
  ["lamp", "Lamp"],
  ["television", "Film"],
  ["coffee", "Morning"],
  ["kitchen", "Cooking"],
  ["office", "Work"],
  ["living-room", "Cosy"],
  ["sound", "Party"],
  ["alarm-night", "Night"],
  ["door", "Leaving"],
];

/** Make, change and delete the scenes of one room, or of the whole house. */
export function SceneSettings({
  roomId,
  scenes,
  lamps,
  onChange,
}: {
  roomId?: string;
  scenes: Scene[];
  /** Those a scene here can set. */
  lamps: Lamp[];
  onChange: () => void;
}) {
  /** The id of the scene being changed; "" is a new one. */
  const [editing, setEditing] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const done = () => {
    setEditing(null);
    setError(null);
    onChange();
  };
  const remove = async (id: string) => {
    try {
      await deleteScene(id);
      done();
    } catch (e) {
      setError(`Could not delete (${errorText(e)})`);
    }
  };

  return (
    <details className={card}>
      <summary className="cursor-pointer text-lg font-medium">
        {roomId ? "Change scenes" : "Change scenes for the whole house"}
      </summary>
      <div className="mt-3 space-y-3">
        {editing === null && (
          <>
            {scenes.map(({ config }) => (
              <div key={config.id} className="flex items-center gap-3">
                <Icon name={(config.icon || "light") as IconName} className="h-6 w-6" />
                <span className="mr-auto">{config.name}</span>
                <button
                  type="button"
                  className={quietButton}
                  aria-label={`Change ${config.name}`}
                  onClick={() => setEditing(config.id)}
                >
                  Change
                </button>
              </div>
            ))}
            {lamps.length > 0 ? (
              <>
                <p className="text-sm text-white/60">
                  Set the lights the way you want them, then save them as a scene.
                </p>
                <button type="button" className={button} onClick={() => setEditing("")}>
                  Save as a scene
                </button>
              </>
            ) : (
              <p className="text-sm text-white/60">No light here has reported yet.</p>
            )}
          </>
        )}
        {editing !== null && (
          <SceneForm
            key={editing}
            scene={scenes.find((s) => s.config.id === editing)}
            roomId={roomId}
            lamps={lamps}
            onDone={done}
            onCancel={() => setEditing(null)}
            onDelete={() => void remove(editing)}
          />
        )}
        <p role="status" className="text-sm text-amber-400 empty:hidden">
          {error}
        </p>
      </div>
    </details>
  );
}

function SceneForm({
  scene,
  roomId,
  lamps,
  onDone,
  onCancel,
  onDelete,
}: {
  scene: Scene | undefined;
  roomId: string | undefined;
  lamps: Lamp[];
  onDone: () => void;
  onCancel: () => void;
  onDelete: () => void;
}) {
  const old = scene?.config;
  const [name, setName] = useState(old?.name ?? "");
  const [icon, setIcon] = useState(old?.icon || "light");
  const [mode, setMode] = useState<HouseMode | "">(old?.house ?? "");
  const [capture, setCapture] = useState(!old);
  const [chosen, setChosen] = useState(old ? Object.keys(old.lights) : lamps.map((l) => l.ref));
  const [confirming, setConfirming] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  // Also those that have left the room.
  const options = [
    ...lamps,
    ...chosen
      .filter((ref) => !lamps.some((l) => l.ref === ref))
      .map((ref) => ({ ref, label: `${ref} (not here)`, on: null })),
  ];

  const save = async () => {
    if (capture && chosen.length === 0) {
      setError("Choose at least one light.");
      return;
    }
    setBusy(true);
    setError(null);
    try {
      await saveScene(
        {
          // Keep what this form doesn't show.
          ...(old ?? { transition: "1s" }),
          name: name.trim(),
          icon,
          room: old ? old.room : roomId,
          house: mode || undefined,
        },
        capture ? chosen : [],
      );
      onDone();
    } catch (e) {
      setError(`Could not save (${errorText(e)})`);
      setBusy(false);
    }
  };

  return (
    <form
      className="space-y-4"
      onSubmit={(e) => {
        e.preventDefault();
        void save();
      }}
    >
      <div className="flex flex-wrap items-end gap-3">
        <label className="grow text-sm text-white/70">
          Name
          <input
            required
            maxLength={40}
            value={name}
            onChange={(e) => setName(e.target.value)}
            className={`${field} mt-1 w-full`}
          />
        </label>
        <label className="text-sm text-white/70">
          Icon
          <span className="mt-1 flex items-center gap-2">
            <Icon name={icon as IconName} className="h-7 w-7" />
            <select value={icon} onChange={(e) => setIcon(e.target.value)} className={field}>
              {/* A file can name any icon. */}
              {!SCENE_ICONS.some(([value]) => value === icon) && <option>{icon}</option>}
              {SCENE_ICONS.map(([value, label]) => (
                <option key={value} value={value}>
                  {label}
                </option>
              ))}
            </select>
          </span>
        </label>
        {!roomId && (
          <label className="text-sm text-white/70">
            House
            <select
              value={mode}
              onChange={(e) => setMode(e.target.value as HouseMode | "")}
              className={`${field} mt-1 block`}
            >
              <option value="">Leave as it is</option>
              {MODES.map(([value, label]) => (
                <option key={value} value={value}>
                  Set to {label}
                </option>
              ))}
            </select>
          </label>
        )}
      </div>
      {old && (
        <label className="flex min-h-11 items-center gap-3">
          <input
            type="checkbox"
            className="h-5 w-5 accent-emerald-600"
            checked={capture}
            onChange={(e) => setCapture(e.target.checked)}
          />
          Replace its light with how the lamps are now
        </label>
      )}
      {capture && (
        <fieldset>
          <legend className="text-sm text-white/70">Lights, saved as they are now</legend>
          {options.map(({ ref, label, on }) => (
            <label key={ref} className="flex min-h-11 items-center gap-3">
              <input
                type="checkbox"
                className="h-5 w-5 accent-emerald-600"
                checked={chosen.includes(ref)}
                onChange={(e) =>
                  setChosen(e.target.checked ? [...chosen, ref] : chosen.filter((c) => c !== ref))
                }
              />
              {label}
              {on !== null && (
                <span className="ml-auto text-xs text-white/50">{on ? "On" : "Off"}</span>
              )}
            </label>
          ))}
        </fieldset>
      )}
      <div className="flex flex-wrap items-center gap-3">
        <button type="submit" disabled={busy} className={button}>
          Save scene
        </button>
        <button type="button" disabled={busy} className={quietButton} onClick={onCancel}>
          Cancel
        </button>
        {old && (
          <button
            type="button"
            disabled={busy}
            className={quietButton}
            onClick={() => (confirming ? onDelete() : setConfirming(true))}
          >
            {confirming ? `Really delete ${old.name}?` : "Delete"}
          </button>
        )}
      </div>
      <p role="status" className="text-sm text-amber-400 empty:hidden">
        {error}
      </p>
    </form>
  );
}
