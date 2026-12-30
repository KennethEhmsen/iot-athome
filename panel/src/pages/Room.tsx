import { useEffect, useState } from "react";
import { Link, useNavigate, useParams } from "react-router-dom";
import type { Device } from "../api/devices";
import {
  deleteRoom,
  listRooms,
  setDeviceRooms,
  updateRoom,
  type Room as RoomInfo,
} from "../api/rooms";
import { DeviceRow } from "../components/DeviceRow";
import { RoomForm } from "../components/RoomForm";
import { SceneButtons, SceneSettings } from "../components/Scenes";
import { RoomLight } from "../components/RoomLight";
import { StatusBadge } from "../components/StatusBadge";
import { card, quietButton } from "../components/styles";
import { Icon } from "../icons/Icon";
import type { IconName } from "../icons/names";
import { lampsIn } from "../lamps";
import { deviceName, errorText, useLiveDevices } from "../live";
import { useAdmin } from "../useAdmin";
import { useHouse } from "../useHouse";

export default function Room() {
  const { id = "" } = useParams<{ id: string }>();
  const { devices, valuesOf, replaceDevice, loading, status } = useLiveDevices();
  const { house, error: houseError, refresh, act } = useHouse();
  const admin = useAdmin();
  const [room, setRoom] = useState<RoomInfo | null | undefined>();
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    let alive = true;
    setRoom(undefined);
    listRooms().then(
      (rooms) => alive && setRoom(rooms.find((r) => r.id === id) ?? null),
      (e: unknown) => alive && setError(errorText(e)),
    );
    return () => {
      alive = false;
    };
  }, [id]);

  if (error) return <p className="text-sm text-amber-400">Could not load the room ({error}).</p>;
  if (room === undefined) return <p className="text-white/60">Loading&hellip;</p>;
  if (room === null) {
    return (
      <p>
        There is no such room.{" "}
        <Link to="/rooms" className="underline">
          All rooms
        </Link>
      </p>
    );
  }

  const inRoom = devices.filter((d) => d.rooms.includes(id));
  const lamps = lampsIn(inRoom, valuesOf);
  const scenes = house?.scenes.filter((s) => s.config.room === id) ?? [];
  return (
    <section className="space-y-6">
      <div className="flex items-center gap-3">
        <Icon name={(room.icon || "home") as IconName} className="h-8 w-8" />
        <h2 className="mr-auto text-2xl font-semibold">{room.name}</h2>
        <StatusBadge status={status} />
      </div>
      {houseError && (
        <p className="text-sm text-amber-400">Scenes are unavailable ({houseError}).</p>
      )}
      {scenes.length > 0 && (
        <SceneButtons scenes={scenes} undo={house?.undo ?? null} lamps={lamps} act={act} />
      )}
      {!loading && inRoom.length === 0 && (
        <p className="text-white/60">No devices here yet.{admin && " Choose them below."}</p>
      )}
      <ul className="space-y-2">
        {inRoom.map((d) => (
          <DeviceRow key={d.id} device={d} values={valuesOf(d)} online={status === "open"} />
        ))}
      </ul>
      {admin && house && (
        <SceneSettings
          key={`scenes-${id}`}
          roomId={id}
          scenes={scenes}
          lamps={lamps}
          onChange={() => void refresh()}
        />
      )}
      <RoomLight key={id} admin={admin} roomId={id} devices={devices} valuesOf={valuesOf} />
      {admin && (
        <>
          <DevicePicker roomId={id} devices={devices} onChange={replaceDevice} />
          <RoomSettings room={room} onChange={setRoom} />
        </>
      )}
    </section>
  );
}

function DevicePicker({
  roomId,
  devices,
  onChange,
}: {
  roomId: string;
  devices: Device[];
  onChange: (device: Device) => void;
}) {
  const [saving, setSaving] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);

  const toggle = async (device: Device) => {
    setSaving(device.id);
    setError(null);
    const others = device.rooms.filter((r) => r !== roomId);
    try {
      const rooms = device.rooms.includes(roomId) ? others : [...others, roomId];
      onChange(await setDeviceRooms(device.id, rooms));
    } catch (e) {
      setError(`Could not save (${errorText(e)})`);
    } finally {
      setSaving(null);
    }
  };

  return (
    <details className={card}>
      <summary className="cursor-pointer text-lg font-medium">Devices in this room</summary>
      <ul className="mt-3 grid gap-x-6 sm:grid-cols-2">
        {devices.map((d) => (
          <li key={d.id}>
            <label className="flex min-h-11 items-center gap-3">
              <input
                type="checkbox"
                className="h-5 w-5 accent-emerald-600"
                // While saving, what was asked for.
                checked={d.rooms.includes(roomId) !== (saving === d.id)}
                disabled={saving !== null}
                onChange={() => void toggle(d)}
              />
              {deviceName(d)}
              <span className="ml-auto text-xs text-white/50">{d.integration}</span>
            </label>
          </li>
        ))}
      </ul>
      {devices.length === 0 && <p className="mt-3 text-white/60">No devices yet.</p>}
      <p role="status" className="text-sm text-amber-400">
        {error}
      </p>
    </details>
  );
}

function RoomSettings({ room, onChange }: { room: RoomInfo; onChange: (room: RoomInfo) => void }) {
  const [confirming, setConfirming] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const navigate = useNavigate();

  const remove = async () => {
    setError(null);
    try {
      await deleteRoom(room.id);
      navigate("/rooms");
    } catch (e) {
      setConfirming(false);
      setError(`Could not delete (${errorText(e)})`);
    }
  };

  return (
    <details className={card}>
      <summary className="cursor-pointer text-lg font-medium">Name and icon</summary>
      <div className="mt-3 space-y-4">
        <RoomForm
          room={room}
          submit="Save room"
          onSubmit={async (name, icon) => onChange(await updateRoom({ id: room.id, name, icon }))}
        />
        {confirming ? (
          <div className="flex flex-wrap items-center gap-3">
            <span className="text-sm">
              Delete {room.name} and its automatic light? The devices stay.
            </span>
            <button
              type="button"
              className="h-11 rounded-lg bg-rose-700 px-4 text-sm font-medium hover:bg-rose-600"
              onClick={() => void remove()}
            >
              Delete
            </button>
            <button type="button" className={quietButton} onClick={() => setConfirming(false)}>
              Keep
            </button>
          </div>
        ) : (
          <button type="button" className={quietButton} onClick={() => setConfirming(true)}>
            Delete room
          </button>
        )}
        <p role="status" className="text-sm text-amber-400">
          {error}
        </p>
      </div>
    </details>
  );
}
