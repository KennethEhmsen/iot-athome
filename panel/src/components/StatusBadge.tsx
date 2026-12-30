import type { StreamStatus } from "../api/stream";

/** Whether live values are coming in. */
export function StatusBadge({ status }: { status: StreamStatus }) {
  const classes: Record<StreamStatus, string> = {
    open: "bg-emerald-500/20 text-emerald-300 border-emerald-500/30",
    connecting: "bg-amber-500/20 text-amber-300 border-amber-500/30",
    closed: "bg-rose-500/20 text-rose-300 border-rose-500/30",
  };
  return (
    <span
      className={`text-xs border rounded px-2 py-0.5 font-mono ${classes[status]}`}
      aria-label={`stream ${status}`}
    >
      {status}
    </span>
  );
}
