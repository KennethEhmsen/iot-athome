import { DeviceRow } from "../components/DeviceRow";
import { StatusBadge } from "../components/StatusBadge";
import { useLiveDevices } from "../live";

export default function Devices() {
  const { devices, valuesOf, loading, error, status } = useLiveDevices();

  return (
    <section className="space-y-4">
      <div className="flex items-center justify-between">
        <h2 className="text-2xl font-semibold">Devices</h2>
        <StatusBadge status={status} />
      </div>
      {loading && <p className="text-white/60">Loading&hellip;</p>}
      {error && (
        <p className="text-amber-400 text-sm">
          Gateway unreachable ({error}). Bring up the stack with <code>just dev</code> and the
          registry + gateway binaries.
        </p>
      )}
      {!loading && !error && devices.length === 0 && (
        <p className="text-white/60">
          No devices yet. Pair one via a running adapter (e.g.{" "}
          <code>mosquitto_pub zigbee2mqtt/&lt;name&gt;</code>).
        </p>
      )}
      <ul className="space-y-2">
        {devices.map((d) => (
          <DeviceRow key={d.id} device={d} values={valuesOf(d)} online={status === "open"} />
        ))}
      </ul>
    </section>
  );
}
