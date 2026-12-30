import { useState } from "react";
import type { Room } from "../api/rooms";
import { Icon } from "../icons/Icon";
import type { IconName } from "../icons/names";
import { errorText } from "../live";
import { button, field } from "./styles";

const ROOM_ICONS: [IconName, string][] = [
  ["living-room", "Living room"],
  ["kitchen", "Kitchen"],
  ["bedroom", "Bedroom"],
  ["bathroom", "Bathroom"],
  ["office", "Office"],
  ["door", "Hall"],
  ["washer", "Utility room"],
  ["garage-closed", "Garage"],
  ["garden", "Outdoors"],
  ["home", "Other"],
];

/** Name and icon of a room, new or existing. */
export function RoomForm({
  room,
  submit,
  onSubmit,
}: {
  room?: Room;
  submit: string;
  onSubmit: (name: string, icon: string) => Promise<void>;
}) {
  const [name, setName] = useState(room?.name ?? "");
  const [icon, setIcon] = useState(room?.icon || "living-room");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const save = async () => {
    setBusy(true);
    setError(null);
    try {
      await onSubmit(name.trim(), icon);
      if (!room) setName("");
    } catch (e) {
      setError(errorText(e));
    } finally {
      setBusy(false);
    }
  };

  return (
    <form
      className="flex flex-wrap items-end gap-3"
      onSubmit={(e) => {
        e.preventDefault();
        void save();
      }}
    >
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
            {ROOM_ICONS.map(([value, label]) => (
              <option key={value} value={value}>
                {label}
              </option>
            ))}
          </select>
        </span>
      </label>
      <button type="submit" disabled={busy} className={button}>
        {submit}
      </button>
      <p role="status" className="w-full text-sm text-amber-400 empty:hidden">
        {error}
      </p>
    </form>
  );
}
