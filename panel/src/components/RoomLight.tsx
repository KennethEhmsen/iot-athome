import { useEffect, useState, type ReactNode } from "react";
import type { Device } from "../api/devices";
import {
  getRoomLight,
  putRoomLight,
  type RoomLight as Light,
  type RoomLightConfig,
  type RoomLightStatus,
} from "../api/rooms";
import { deviceName, errorText, type DeviceValues } from "../live";
import { fromMinutes, toMinutes } from "../span";
import { button, card, field, quietButton } from "./styles";

const POLL_MS = 5_000;

/** Integrations whose lights take a combined on, brightness and fade command. */
const LIGHT_INTEGRATIONS = ["zigbee2mqtt"];

/** What the engine assumes for settings that are left out. */
const DEFAULTS = {
  enabled: true,
  occupied_by: [],
  lights: [],
  only_when_dark: true,
  dark_below: 40,
  off_after: "5m",
  dim_before_off: "30s",
  manual_hold: "1h",
  levels: [{ from: "00:00", brightness: 80 }],
} satisfies RoomLightConfig;

interface Option {
  value: string;
  label: string;
}

interface Choices {
  sensors: Option[];
  lights: Option[];
  lux: Option[];
}

/** What the room's devices offer. Devices show up once they have reported. */
function choicesIn(devices: Device[], valuesOf: (d: Device) => DeviceValues | undefined): Choices {
  const choices: Choices = { sensors: [], lights: [], lux: [] };
  for (const d of devices) {
    const label = deviceName(d);
    for (const [key, { value, subject }] of Object.entries(valuesOf(d) ?? {})) {
      if (["motion", "occupancy", "presence"].includes(key) && typeof value === "boolean") {
        choices.sensors.push({ value: subject, label: `${label} (${key})` });
      } else if (key === "illuminance" && typeof value === "number") {
        choices.lux.push({ value: subject, label: `${label} (now ${value} lux)` });
      } else if (key === "switch" && LIGHT_INTEGRATIONS.includes(d.integration)) {
        choices.lights.push({ value: subject.split(".").slice(1, 3).join("/"), label });
      }
    }
  }
  return choices;
}

/** Keep what is chosen in the list, also when its device has left the room. */
const withChosen = (options: Option[], chosen: string[]) => [
  ...options,
  ...chosen
    .filter((value) => !options.some((o) => o.value === value))
    .map((value) => ({ value, label: `${value} (not in this room)` })),
];

/** Automatic light in one room: what it is doing, and its settings. */
export function RoomLight({
  roomId,
  devices,
  valuesOf,
}: {
  roomId: string;
  devices: Device[];
  valuesOf: (d: Device) => DeviceValues | undefined;
}) {
  const [light, setLight] = useState<Light | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [editing, setEditing] = useState(false);

  useEffect(() => {
    let alive = true;
    const load = () =>
      getRoomLight(roomId).then(
        (l) => {
          if (!alive) return;
          setLight(l);
          setError(null);
        },
        (e: unknown) => alive && setError(errorText(e)),
      );
    void load();
    const timer = setInterval(() => void load(), POLL_MS);
    return () => {
      alive = false;
      clearInterval(timer);
    };
  }, [roomId]);

  const choices = choicesIn(
    devices.filter((d) => d.rooms.includes(roomId)),
    valuesOf,
  );
  const config = light?.config;
  const save = async (next: RoomLightConfig) => {
    setLight(await putRoomLight(roomId, next));
    setError(null);
  };

  return (
    <div className={`${card} space-y-3`}>
      <div className="flex flex-wrap items-center gap-3">
        <h3 className="mr-auto text-lg font-medium">Automatic light</h3>
        {light && !editing && (
          <button type="button" className={quietButton} onClick={() => setEditing(true)}>
            {config ? "Change" : "Set up"}
          </button>
        )}
      </div>
      {error && <p className="text-sm text-amber-400">Automatic light is unavailable ({error}).</p>}
      {light && !error && <StatusText light={light} label={(l) => nameOf(l, choices.lights)} />}
      {light && editing && (
        <LightForm
          config={config ?? DEFAULTS}
          choices={choices}
          onSave={async (next) => {
            await save(next);
            setEditing(false);
          }}
          onCancel={() => setEditing(false)}
        />
      )}
    </div>
  );
}

const nameOf = (value: string, options: Option[]) =>
  options.find((o) => o.value === value)?.label ?? value;

function StatusText({ light, label }: { light: Light; label: (light: string) => string }) {
  if (!light.config) {
    return (
      <p className="text-white/60">
        Turn the light on when someone comes in and it is dark, and off when the room is empty.
      </p>
    );
  }
  if (!light.status) return <p className="text-white/60">Turned off. Nothing happens by itself.</p>;
  const { headline, detail } = describe(light.status);
  return (
    <div>
      <p>{headline}</p>
      {detail && <p className="text-sm text-white/60">{detail}</p>}
      {light.status.silent.length > 0 && (
        <p className="text-sm text-amber-400">
          No answer from {light.status.silent.map(label).join(", ")}.
        </p>
      )}
    </div>
  );
}

function describe(s: RoomLightStatus): { headline: string; detail?: string } {
  const time =
    s.off_at && new Date(s.off_at).toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" });
  const goesOff = time ? `Goes off at ${time} if nobody comes.` : "Someone is in the room.";
  switch (s.phase) {
    case "auto":
      return { headline: "On, turned on automatically.", detail: goesOff };
    case "dimming":
      return { headline: "About to go off. Move to keep the light." };
    case "manual":
      return s.light_on
        ? { headline: "On, set by someone. Left alone while the room is in use.", detail: goesOff }
        : { headline: "Turned off by someone. Automatic again once the room is empty." };
    case "empty":
      if (s.dark === null) {
        return {
          headline: "Can't tell whether it is dark, so the light stays off.",
          detail: "Choose a light sensor, or set the house's location for the engine.",
        };
      }
      return s.occupied && !s.dark
        ? { headline: "Off. Someone is here, but it is light enough." }
        : { headline: "Ready. Waiting for someone to come in." };
  }
}

function LightForm({
  config,
  choices,
  onSave,
  onCancel,
}: {
  config: RoomLightConfig;
  choices: Choices;
  onSave: (config: RoomLightConfig) => Promise<void>;
  onCancel: () => void;
}) {
  const [form, setForm] = useState({ ...DEFAULTS, ...config });
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const set = (change: Partial<typeof form>) => setForm((f) => ({ ...f, ...change }));
  const lux = form.lux ?? "";

  const save = async () => {
    if (!form.occupied_by.length) {
      setError("Choose at least one motion or presence sensor.");
      return;
    }
    if (!form.lights.length) {
      setError("Choose at least one light.");
      return;
    }
    setBusy(true);
    setError(null);
    try {
      await onSave(form);
    } catch (e) {
      setError(`Could not save (${errorText(e)})`);
      setBusy(false);
    }
  };

  return (
    <form
      className="space-y-5 border-t border-white/10 pt-4"
      onSubmit={(e) => {
        e.preventDefault();
        void save();
      }}
    >
      <Check label="Turned on" checked={form.enabled} onChange={(enabled) => set({ enabled })} />
      <Checks
        legend="Someone is here when one of these says so"
        none="No motion or presence sensor in this room has reported yet."
        options={withChosen(choices.sensors, form.occupied_by)}
        chosen={form.occupied_by}
        onChange={(occupied_by) => set({ occupied_by })}
      />
      <Checks
        legend="Lights"
        none="No light in this room has reported yet."
        options={withChosen(choices.lights, form.lights)}
        chosen={form.lights}
        onChange={(lights) => set({ lights })}
      />
      <div className="space-y-2">
        <Check
          label="Only when it is dark"
          checked={form.only_when_dark}
          onChange={(only_when_dark) => set({ only_when_dark })}
        />
        {form.only_when_dark && (
          <div className="flex flex-wrap items-end gap-3">
            <label className="text-sm text-white/70">
              Decided by
              <select
                className={`${field} mt-1 block max-w-full`}
                value={lux}
                onChange={(e) => set({ lux: e.target.value || undefined })}
              >
                <option value="">The sun</option>
                {withChosen(choices.lux, lux ? [lux] : []).map((o) => (
                  <option key={o.value} value={o.value}>
                    {o.label}
                  </option>
                ))}
              </select>
            </label>
            {lux && (
              <NumberField
                label="Dark below (lux)"
                min={1}
                max={10000}
                value={form.dark_below}
                onChange={(dark_below) => set({ dark_below })}
              />
            )}
          </div>
        )}
      </div>
      <Levels levels={form.levels} onChange={(levels) => set({ levels })} />
      <div className="flex flex-wrap items-end gap-3">
        <NumberField
          label="Off when empty for (minutes)"
          min={0.5}
          max={1440}
          step={0.5}
          value={toMinutes(form.off_after)}
          onChange={(m) => set({ off_after: fromMinutes(m) })}
        />
        <NumberField
          label="If set by hand, off after (minutes)"
          min={1}
          max={1440}
          step={0.5}
          value={toMinutes(form.manual_hold)}
          onChange={(m) => set({ manual_hold: fromMinutes(m) })}
        />
      </div>
      <Check
        label="Dim the light before it goes off"
        checked={form.dim_before_off !== null}
        onChange={(dim) =>
          set({ dim_before_off: dim ? (config.dim_before_off ?? DEFAULTS.dim_before_off) : null })
        }
      />
      <div className="flex flex-wrap items-center gap-3">
        <button type="submit" disabled={busy} className={button}>
          Save
        </button>
        <button type="button" disabled={busy} className={quietButton} onClick={onCancel}>
          Cancel
        </button>
        <p role="status" className="text-sm text-amber-400">
          {error}
        </p>
      </div>
    </form>
  );
}

type Level = NonNullable<RoomLightConfig["levels"]>[number];

function Levels({ levels, onChange }: { levels: Level[]; onChange: (levels: Level[]) => void }) {
  const change = (at: number, part: Partial<Level>) =>
    onChange(levels.map((l, i) => (i === at ? { ...l, ...part } : l)));
  return (
    <Group legend="Brightness by time of day">
      {levels.map((level, i) => (
        <div key={i} className="mb-2 flex flex-wrap items-end gap-3">
          <label className="text-sm text-white/70">
            From
            <input
              type="time"
              required
              className={`${field} mt-1 block [color-scheme:dark]`}
              value={level.from.slice(0, 5)}
              onChange={(e) => change(i, { from: e.target.value })}
            />
          </label>
          <NumberField
            label="Percent"
            min={1}
            max={100}
            value={level.brightness}
            onChange={(brightness) => change(i, { brightness })}
          />
          {levels.length > 1 && (
            <button
              type="button"
              className={quietButton}
              aria-label={`Remove brightness from ${level.from}`}
              onClick={() => onChange(levels.filter((_, at) => at !== i))}
            >
              Remove
            </button>
          )}
        </div>
      ))}
      <button
        type="button"
        className={quietButton}
        onClick={() => onChange([...levels, { from: "22:30", brightness: 15 }])}
      >
        Add a time
      </button>
    </Group>
  );
}

function Checks({
  legend,
  none,
  options,
  chosen,
  onChange,
}: {
  legend: string;
  none: string;
  options: Option[];
  chosen: string[];
  onChange: (chosen: string[]) => void;
}) {
  return (
    <Group legend={legend}>
      {options.map((o) => (
        <Check
          key={o.value}
          label={o.label}
          checked={chosen.includes(o.value)}
          onChange={(on) =>
            onChange(on ? [...chosen, o.value] : chosen.filter((c) => c !== o.value))
          }
        />
      ))}
      {options.length === 0 && <p className="text-sm text-amber-400">{none}</p>}
    </Group>
  );
}

const Group = ({ legend, children }: { legend: string; children: ReactNode }) => (
  <fieldset>
    <legend className="mb-1 text-sm text-white/70">{legend}</legend>
    {children}
  </fieldset>
);

const Check = ({
  label,
  checked,
  onChange,
}: {
  label: string;
  checked: boolean;
  onChange: (checked: boolean) => void;
}) => (
  <label className="flex min-h-11 items-center gap-3">
    <input
      type="checkbox"
      className="h-5 w-5 shrink-0 accent-emerald-600"
      checked={checked}
      onChange={(e) => onChange(e.target.checked)}
    />
    {label}
  </label>
);

function NumberField({
  label,
  value,
  onChange,
  ...limits
}: {
  label: string;
  value: number;
  onChange: (value: number) => void;
  min: number;
  max: number;
  step?: number;
}) {
  // Its own text, so that it can be empty while someone types.
  const [text, setText] = useState(String(value));
  useEffect(() => setText((t) => (Number(t) === value ? t : String(value))), [value]);
  return (
    <label className="text-sm text-white/70">
      {label}
      <input
        type="number"
        required
        {...limits}
        className={`${field} mt-1 block w-28`}
        value={text}
        onChange={(e) => {
          setText(e.target.value);
          if (e.target.value && e.target.validity.valid) onChange(e.target.valueAsNumber);
        }}
      />
    </label>
  );
}
