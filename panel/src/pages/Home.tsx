import { useEffect, useState } from "react";
import { Link } from "react-router-dom";
import { sendSwitchCommand } from "../api/devices";
import { setHouseMode, type House, type HouseMode, type Scene } from "../api/house";
import { listRooms, type Room } from "../api/rooms";
import { SceneButtons, SceneSettings } from "../components/Scenes";
import { StatusBadge } from "../components/StatusBadge";
import { card, quietButton } from "../components/styles";
import { Icon } from "../icons/Icon";
import type { IconName } from "../icons/names";
import { lampsIn, type Lamp } from "../lamps";
import { errorText, useLiveDevices } from "../live";
import { MODES } from "../modes";
import { useAdmin } from "../useAdmin";
import { useHouse } from "../useHouse";

export default function Home() {
  const { devices, valuesOf, status } = useLiveDevices();
  const { house, error, refresh, act } = useHouse();
  const admin = useAdmin();
  const [rooms, setRooms] = useState<Room[] | null>(null);
  const [roomsError, setRoomsError] = useState<string | null>(null);

  useEffect(() => {
    let alive = true;
    listRooms().then(
      (r) => alive && setRooms(r),
      (e: unknown) => alive && setRoomsError(errorText(e)),
    );
    return () => {
      alive = false;
    };
  }, []);

  const lamps = lampsIn(devices, valuesOf);
  const scenes = house?.scenes ?? [];
  // A scene outlives its room. It must not disappear with it.
  const ofHouse = scenes.filter(
    ({ config }) => !config.room || (rooms && !rooms.some((r) => r.id === config.room)),
  );

  return (
    <section className="space-y-6">
      <div className="flex items-center gap-3">
        <h2 className="mr-auto text-2xl font-semibold">Home</h2>
        <StatusBadge status={status} />
      </div>
      {error && (
        <p className="text-sm text-amber-400">Scenes and house mode are unavailable ({error}).</p>
      )}
      {house && <Mode mode={house.mode} act={act} />}
      {ofHouse.length > 0 && (
        <SceneButtons scenes={ofHouse} undo={house?.undo ?? null} lamps={lamps} act={act} />
      )}
      {roomsError && <p className="text-sm text-amber-400">Could not load rooms ({roomsError}).</p>}
      {rooms?.length === 0 && (
        <p className="text-white/60">
          No rooms yet.{" "}
          <Link to="/rooms" className="underline">
            {admin ? "Add the first one" : "Rooms"}
          </Link>
        </p>
      )}
      <ul className="grid gap-4 md:grid-cols-2">
        {rooms?.map((room) => (
          <RoomCard
            key={room.id}
            room={room}
            lamps={lampsIn(
              devices.filter((d) => d.rooms.includes(room.id)),
              valuesOf,
            )}
            scenes={scenes.filter((s) => s.config.room === room.id)}
            undo={house?.undo ?? null}
            online={status === "open"}
            act={act}
          />
        ))}
      </ul>
      {admin && house && (
        <SceneSettings scenes={ofHouse} lamps={lamps} onChange={() => void refresh()} />
      )}
    </section>
  );
}

type Act = (action: () => Promise<House>) => Promise<void>;

function Mode({ mode, act }: { mode: HouseMode; act: Act }) {
  const [error, setError] = useState<string | null>(null);
  const change = async (to: HouseMode) => {
    setError(null);
    try {
      await act(() => setHouseMode(to));
    } catch (e) {
      setError(`Could not change (${errorText(e)})`);
    }
  };
  return (
    <div>
      <div role="group" aria-label="House mode" className="grid grid-cols-3 gap-2">
        {MODES.map(([value, label, icon]) => (
          <button
            key={value}
            type="button"
            aria-pressed={mode === value}
            onClick={() => void change(value)}
            className={`flex min-h-14 items-center justify-center gap-2 rounded-xl border font-medium ${
              mode === value
                ? "border-emerald-500 bg-emerald-700"
                : "border-white/20 bg-white/5 hover:bg-white/10"
            }`}
          >
            <Icon name={icon} className="h-6 w-6" />
            {label}
          </button>
        ))}
      </div>
      <p role="status" className="mt-2 text-sm text-amber-400 empty:hidden">
        {error}
      </p>
    </div>
  );
}

function RoomCard({
  room,
  lamps,
  scenes,
  undo,
  online,
  act,
}: {
  room: Room;
  lamps: Lamp[];
  scenes: Scene[];
  undo: string | null;
  online: boolean;
  act: Act;
}) {
  const [error, setError] = useState<string | null>(null);
  // A plug may have a freezer in it, unless a scene here says it is a lamp.
  const known = lamps.filter((l) => l.dims || scenes.some((s) => l.ref in s.config.lights));
  const on = known.filter((l) => l.on);
  const allOff = async () => {
    setError(null);
    try {
      await Promise.all(on.map((l) => sendSwitchCommand(l.deviceId, false)));
    } catch (e) {
      setError(`Could not turn everything off (${errorText(e)})`);
    }
  };
  return (
    <li className={`${card} space-y-3`}>
      <div className="flex items-center gap-3">
        <Link to={`/rooms/${room.id}`} className="mr-auto flex min-h-11 items-center gap-3">
          <Icon name={(room.icon || "home") as IconName} className="h-8 w-8 shrink-0" />
          <span>
            <span className="block font-medium">{room.name}</span>
            <span className="text-sm text-white/60">{lightText(known.length, on.length)}</span>
          </span>
        </Link>
        {on.length > 0 && (
          <button
            type="button"
            className={quietButton}
            disabled={!online}
            aria-label={`Lights off in ${room.name}`}
            onClick={() => void allOff()}
          >
            Lights off
          </button>
        )}
      </div>
      {scenes.length > 0 && <SceneButtons scenes={scenes} undo={undo} lamps={lamps} act={act} />}
      <p role="status" className="text-sm text-amber-400 empty:hidden">
        {error}
      </p>
    </li>
  );
}

function lightText(lamps: number, on: number) {
  if (lamps === 0) return "No lights";
  if (on === 0) return "Lights are off";
  return on === 1 ? "1 light on" : `${on} lights on`;
}
