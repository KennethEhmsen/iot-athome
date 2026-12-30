import { useEffect, useRef, useState } from "react";
import { sendValueCommand, type Color, type SettableValues } from "../api/devices";
import { CONFIRM_TIMEOUT_MS } from "./SwitchToggle";

/** A drag sends a command when it pauses, not for every pixel. */
export const SEND_DELAY_MS = 200;

/**
 * Brightness and colour sliders for one light. A slider shows what the user
 * asked for until the light reports it back or fails to within
 * CONFIRM_TIMEOUT_MS, then what the light reported.
 */
export function LightControls({
  deviceId,
  name,
  brightness,
  color,
  disabled,
}: {
  deviceId: string;
  name: string;
  brightness: number | undefined;
  color: Color | undefined;
  disabled: boolean;
}) {
  return (
    <div className="grid gap-x-6 sm:grid-cols-2">
      {brightness !== undefined && (
        <Brightness {...{ deviceId, name, disabled }} reported={brightness} />
      )}
      {color !== undefined && <ColorSliders {...{ deviceId, name, disabled }} reported={color} />}
    </div>
  );
}

interface ControlProps<T> {
  deviceId: string;
  name: string;
  disabled: boolean;
  reported: T;
}

function Brightness({ deviceId, name, disabled, reported }: ControlProps<number>) {
  const { shown, waiting, error, change } = useSetting(
    deviceId,
    "brightness",
    reported,
    (a, b) => Math.abs(a - b) <= 1,
  );
  return (
    <div>
      <Slider
        label="Brightness"
        name={name}
        min={1}
        max={100}
        value={shown}
        text={`${shown}%`}
        track="linear-gradient(to right, #1f2937, #fef3c7)"
        busy={waiting}
        disabled={disabled}
        onChange={change}
      />
      <Status error={error} />
    </div>
  );
}

function ColorSliders({ deviceId, name, disabled, reported }: ControlProps<Color>) {
  const { shown, waiting, error, change } = useSetting(deviceId, "color", reported, sameColor);
  const { hue, saturation } = shown;
  const hues = [0, 60, 120, 180, 240, 300, 360].map((h) => css(h, 100)).join(", ");
  return (
    <div>
      <Slider
        label="Color"
        name={name}
        min={0}
        max={359}
        value={hue}
        text={`${hue}°`}
        track={`linear-gradient(to right, ${hues})`}
        busy={waiting}
        disabled={disabled}
        // White has no hue, so picking one while white has to add colour.
        onChange={(h) => change({ hue: h, saturation: saturation || 100 })}
      />
      <Slider
        label="Saturation"
        name={name}
        min={0}
        max={100}
        value={saturation}
        text={`${saturation}%`}
        track={`linear-gradient(to right, #fff, ${css(hue, 100)})`}
        busy={waiting}
        disabled={disabled}
        onChange={(s) => change({ hue, saturation: s })}
      />
      <Status error={error} />
    </div>
  );
}

/** Hue and saturation at full value, as the light understands them. */
const css = (hue: number, saturation: number) => `hsl(${hue} 100% ${100 - saturation / 2}%)`;

/** Allows for the rounding in the light's own colour space. */
function sameColor(a: Color, b: Color) {
  const turn = Math.abs(a.hue - b.hue) % 360;
  const sameHue = Math.min(turn, 360 - turn) <= 3;
  // The less colour, the less the hue means.
  return Math.abs(a.saturation - b.saturation) <= 2 && (sameHue || b.saturation <= 5);
}

function useSetting<E extends keyof SettableValues>(
  deviceId: string,
  entity: E,
  reported: SettableValues[E],
  same: (a: SettableValues[E], b: SettableValues[E]) => boolean,
) {
  const [wanted, setWanted] = useState<SettableValues[E] | null>(null);
  const [sent, setSent] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const reportedKey = JSON.stringify(reported);
  const latestKey = useRef(reportedKey);
  latestKey.current = reportedKey;

  // Send once the slider rests. A new value cancels the one still waiting.
  useEffect(() => {
    if (wanted === null) return;
    let current = true;
    let timeout: ReturnType<typeof setTimeout>;
    const delay = setTimeout(async () => {
      const before = latestKey.current;
      setSent(true);
      timeout = setTimeout(() => {
        setWanted(null);
        // A light may settle on something else than asked, e.g. the nearest
        // colour it can make. That is still an answer.
        if (latestKey.current === before) setError("No answer from the device");
      }, CONFIRM_TIMEOUT_MS);
      try {
        await sendValueCommand(deviceId, entity, wanted);
      } catch (e) {
        if (!current) return;
        setWanted(null);
        setError(`Could not send (${e instanceof Error ? e.message : String(e)})`);
      }
    }, SEND_DELAY_MS);
    return () => {
      current = false;
      clearTimeout(delay);
      clearTimeout(timeout);
    };
  }, [deviceId, entity, wanted]);

  const confirmed = sent && wanted !== null && same(wanted, reported);
  useEffect(() => {
    if (confirmed) setWanted(null);
  }, [confirmed]);

  // Any change the light reports, even a late one, outdates the error.
  useEffect(() => setError(null), [reportedKey]);

  return {
    shown: wanted ?? reported,
    waiting: sent && wanted !== null,
    error,
    change: (value: SettableValues[E]) => {
      setError(null);
      setSent(false);
      setWanted(value);
    },
  };
}

function Slider({
  label,
  name,
  min,
  max,
  value,
  text,
  track,
  busy,
  disabled,
  onChange,
}: {
  label: string;
  name: string;
  min: number;
  max: number;
  value: number;
  text: string;
  track: string;
  busy: boolean;
  disabled: boolean;
  onChange: (value: number) => void;
}) {
  return (
    <label className={`flex h-11 items-center gap-3 text-sm ${disabled ? "opacity-50" : ""}`}>
      <span className="w-20 shrink-0 text-white/70">{label}</span>
      <input
        type="range"
        aria-label={`${label}, ${name}`}
        aria-valuetext={text}
        aria-busy={busy}
        min={min}
        max={max}
        value={value}
        disabled={disabled}
        onChange={(e) => onChange(e.target.valueAsNumber)}
        className="light-slider min-w-0 flex-1"
        style={{ background: track }}
      />
      <span className={`w-12 shrink-0 text-right ${busy ? "text-white/40" : "text-white/70"}`}>
        {text}
      </span>
    </label>
  );
}

function Status({ error }: { error: string | null }) {
  return (
    <p role="status" className="text-right text-xs text-amber-400">
      {error}
    </p>
  );
}
