import { useEffect, useState } from "react";
import { sendSwitchCommand } from "../api/devices";

/** How long a device gets to report its new state. */
export const CONFIRM_TIMEOUT_MS = 5_000;

/**
 * On/off switch for one device. It always shows the state the device last
 * reported, never the one just asked for: the gateway's reply only says that
 * the command was sent.
 */
export function SwitchToggle({
  deviceId,
  name,
  on,
  disabled,
}: {
  deviceId: string;
  name: string;
  on: boolean;
  disabled: boolean;
}) {
  const [wanted, setWanted] = useState<boolean | null>(null);
  const [error, setError] = useState<string | null>(null);
  const waiting = wanted !== null && wanted !== on;

  useEffect(() => {
    if (!waiting) return;
    const timer = setTimeout(() => {
      setWanted(null);
      setError("No answer from the device");
    }, CONFIRM_TIMEOUT_MS);
    return () => clearTimeout(timer);
  }, [waiting]);

  // Any change the device reports, even a late one, outdates the error.
  useEffect(() => {
    setWanted(null);
    setError(null);
  }, [on]);

  const toggle = async () => {
    setError(null);
    setWanted(!on);
    try {
      await sendSwitchCommand(deviceId, !on);
    } catch (e) {
      setWanted(null);
      setError(`Could not send (${e instanceof Error ? e.message : String(e)})`);
    }
  };

  return (
    <div className="flex flex-col-reverse items-end max-sm:ml-auto sm:flex-row sm:items-center sm:gap-2">
      <span role="status" className="text-right text-xs text-amber-400">
        {error}
      </span>
      <button
        type="button"
        role="switch"
        aria-checked={on}
        aria-label={name}
        aria-busy={waiting}
        disabled={disabled || waiting}
        onClick={() => void toggle()}
        className="flex h-11 items-center gap-2 rounded px-1 text-sm disabled:cursor-not-allowed disabled:opacity-50"
      >
        <span className="w-14 text-right text-white/70">
          {waiting ? "Waiting" : on ? "On" : "Off"}
        </span>
        <span
          className={`flex h-7 w-12 items-center rounded-full border p-0.5 transition-colors ${
            on ? "border-emerald-500 bg-emerald-600" : "border-white/40 bg-white/10"
          }`}
        >
          <span
            className={`h-5 w-5 rounded-full bg-white transition-transform ${on ? "translate-x-5" : ""}`}
          />
        </span>
      </button>
    </div>
  );
}
