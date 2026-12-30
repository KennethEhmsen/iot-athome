import { useEffect, useState } from "react";
import { Link, useNavigate } from "react-router-dom";
import { createRoom, listRooms, type Room } from "../api/rooms";
import { RoomForm } from "../components/RoomForm";
import { card } from "../components/styles";
import { Icon } from "../icons/Icon";
import type { IconName } from "../icons/names";
import { errorText, useLiveDevices } from "../live";
import { useAdmin } from "../useAdmin";

export default function Rooms() {
  const { devices, valuesOf } = useLiveDevices();
  const admin = useAdmin();
  const [rooms, setRooms] = useState<Room[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const navigate = useNavigate();

  useEffect(() => {
    let alive = true;
    listRooms().then(
      (r) => alive && setRooms(r),
      (e: unknown) => alive && setError(errorText(e)),
    );
    return () => {
      alive = false;
    };
  }, []);

  return (
    <section className="space-y-6">
      <h2 className="text-2xl font-semibold">Rooms</h2>
      {error && <p className="text-sm text-amber-400">Could not load rooms ({error}).</p>}
      {!error && !rooms && <p className="text-white/60">Loading&hellip;</p>}
      {rooms?.length === 0 && (
        <p className="text-white/60">
          No rooms yet.{admin && " Add one below, then choose which devices are in it."}
        </p>
      )}
      <ul className="grid gap-4 sm:grid-cols-2 lg:grid-cols-3">
        {rooms?.map((room) => {
          const inRoom = devices.filter((d) => d.rooms.includes(room.id));
          const on = inRoom.filter((d) => valuesOf(d)?.switch?.value === true).length;
          return (
            <li key={room.id}>
              <Link
                to={`/rooms/${room.id}`}
                className={`${card} flex items-center gap-3 hover:bg-white/10`}
              >
                <Icon name={(room.icon || "home") as IconName} className="h-8 w-8" />
                <span>
                  <span className="block font-medium">{room.name}</span>
                  <span className="text-sm text-white/60">
                    {inRoom.length === 1 ? "1 device" : `${inRoom.length} devices`}
                    {on > 0 && `, ${on} on`}
                  </span>
                </span>
              </Link>
            </li>
          );
        })}
      </ul>
      {admin && (
        <div className={card}>
          <h3 className="mb-3 text-lg font-medium">Add a room</h3>
          <RoomForm
            submit="Add room"
            onSubmit={async (name, icon) => {
              const room = await createRoom(name, icon);
              navigate(`/rooms/${room.id}`);
            }}
          />
        </div>
      )}
    </section>
  );
}
