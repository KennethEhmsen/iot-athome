import type { ReactNode } from "react";
import type { HouseMode, Scene } from "../api/house";
import type { Lamp } from "../lamps";
import { MODES } from "../modes";
import {
  DAYS,
  type ActionForm,
  type ConditionForm,
  type Plain,
  type RuleForm as Form,
  type TriggerForm,
} from "../ruleForm";
import { Check, NumberField } from "./fields";
import { card, field, quietButton } from "./styles";

/** Something a device reports, by the subject it reports it on. */
export interface Source {
  subject: string;
  label: string;
  value: unknown;
}

/** What a rule can be made of in this house. */
export interface Parts {
  sources: Source[];
  lamps: Lamp[];
  scenes: Scene[];
}

/** When, if and do, as fields. */
export function RuleForm({
  form,
  parts,
  onChange,
}: {
  form: Form;
  parts: Parts;
  onChange: (form: Form) => void;
}) {
  const set = (change: Partial<Form>) => onChange({ ...form, ...change });
  const first = parts.sources[0];
  const value = (typeof first?.value === "number" ? 0 : (first?.value ?? true)) as Plain;
  const scene = parts.scenes[0]?.config.id ?? "";

  const triggers: Record<string, TriggerForm> = {
    "Something changes": {
      kind: "value",
      subject: first?.subject ?? "",
      test: typeof value === "number" ? "above" : "is",
      value,
      minutes: 0,
    },
    "A button is pressed": { kind: "event", subject: first?.subject ?? "", value: "" },
    "A time of day": { kind: "time", at: "07:00", days: [] },
    "Sunrise or sunset": { kind: "sun", event: "sunset", minutes: 0 },
    "A scene is started": { kind: "scene", scene },
    "The house changes": { kind: "house", mode: "night" },
  };
  const actions: Record<string, ActionForm> = {
    "Set a light": {
      kind: "light",
      target: parts.lamps[0]?.ref ?? "",
      on: true,
      brightness: null,
    },
    "Start a scene": { kind: "scene", scene },
    "Set the house to": { kind: "house", mode: "night" },
    Wait: { kind: "wait", minutes: 5 },
    "Only go on if": { kind: "require", conditions: [] },
  };

  return (
    <div className="space-y-4">
      <label className="block text-sm text-white/70">
        Name
        <input
          maxLength={60}
          value={form.name}
          onChange={(e) => set({ name: e.target.value })}
          className={`${field} mt-1 w-full`}
        />
      </label>
      <Section title="When" hint="Any of these starts the rule.">
        <Rows
          rows={form.triggers}
          name="trigger"
          onChange={(rows) => set({ triggers: rows })}
          render={(row, change) => <Trigger row={row} parts={parts} onChange={change} />}
        />
        <Add
          label="Add a trigger"
          kinds={triggers}
          onAdd={(t) => set({ triggers: [...form.triggers, t] })}
        />
      </Section>
      <Section title="If" hint="All of these have to be true. Without any, the rule always runs.">
        <Conditions
          rows={form.conditions}
          parts={parts}
          onChange={(conditions) => set({ conditions })}
        />
        <Check
          label="Run once when they become true, not again until they have been false"
          checked={form.once}
          onChange={(once) => set({ once })}
        />
      </Section>
      <Section title="Do" hint="In this order.">
        <Rows
          rows={form.actions}
          name="action"
          onChange={(rows) => set({ actions: rows })}
          render={(row, change) => <Action row={row} parts={parts} onChange={change} />}
        />
        <Add
          label="Add an action"
          kinds={actions}
          onAdd={(a) => set({ actions: [...form.actions, a] })}
        />
        {form.actions.some((a) => a.kind === "wait") && (
          <label className="block text-sm text-white/70">
            If it is started again while it waits
            <select
              value={form.mode}
              onChange={(e) => set({ mode: e.target.value as Form["mode"] })}
              className={`${field} mt-1 block max-w-full`}
            >
              <option value="restart">Start over</option>
              <option value="single">Finish, and ignore the new start</option>
              <option value="queued">Finish, then run again</option>
            </select>
          </label>
        )}
      </Section>
    </div>
  );
}

const Section = ({
  title,
  hint,
  children,
}: {
  title: string;
  hint: string;
  children: ReactNode;
}) => (
  <section className={`${card} space-y-3`}>
    <div>
      <h3 className="text-lg font-medium">{title}</h3>
      <p className="text-sm text-white/60">{hint}</p>
    </div>
    {children}
  </section>
);

function Rows<T>({
  rows,
  name,
  onChange,
  render,
}: {
  rows: T[];
  name: string;
  onChange: (rows: T[]) => void;
  render: (row: T, change: (row: T) => void) => ReactNode;
}) {
  return (
    <ul className="space-y-2">
      {rows.map((row, i) => (
        <li key={i} className="flex items-end gap-2 rounded-lg border border-white/10 p-2">
          <div className="flex min-w-0 flex-1 flex-wrap items-end gap-2">
            {render(row, (changed) => onChange(rows.map((r, at) => (at === i ? changed : r))))}
          </div>
          <button
            type="button"
            className={quietButton}
            aria-label={`Remove ${name} ${i + 1}`}
            onClick={() => onChange(rows.filter((_, at) => at !== i))}
          >
            &times;
          </button>
        </li>
      ))}
    </ul>
  );
}

function Add<T>({
  label,
  kinds,
  onAdd,
}: {
  label: string;
  kinds: Record<string, T>;
  onAdd: (row: T) => void;
}) {
  return (
    <select
      aria-label={label}
      value=""
      className={`${field} max-w-full`}
      onChange={(e) => onAdd(structuredClone(kinds[e.target.value]!))}
    >
      <option value="" disabled>
        {label}&hellip;
      </option>
      {Object.keys(kinds).map((kind) => (
        <option key={kind}>{kind}</option>
      ))}
    </select>
  );
}

const Pick = ({
  label,
  value,
  options,
  onChange,
}: {
  label: string;
  value: string;
  options: [value: string, label: string][];
  onChange: (value: string) => void;
}) => (
  <label className="min-w-0 max-w-full text-sm text-white/70">
    {label}
    <select
      value={value}
      onChange={(e) => onChange(e.target.value)}
      className={`${field} mt-1 block w-full max-w-full`}
    >
      {/* Also what is gone, so that it isn't silently replaced. */}
      {!options.some(([v]) => v === value) && (
        <option value={value}>{value ? `${value} (not found)` : "Choose"}</option>
      )}
      {options.map(([v, text]) => (
        <option key={v} value={v}>
          {text}
        </option>
      ))}
    </select>
  </label>
);

const Text = ({
  label,
  value,
  onChange,
}: {
  label: string;
  value: string;
  onChange: (value: string) => void;
}) => (
  <label className="min-w-0 flex-1 text-sm text-white/70">
    {label}
    <input
      value={value}
      onChange={(e) => onChange(e.target.value)}
      className={`${field} mt-1 block w-full min-w-28`}
    />
  </label>
);

const Time = ({
  label,
  value,
  onChange,
}: {
  label: string;
  value: string;
  onChange: (value: string) => void;
}) => (
  <label className="text-sm text-white/70">
    {label}
    <input
      type="time"
      required
      value={value}
      onChange={(e) => e.target.value && onChange(e.target.value)}
      className={`${field} mt-1 block [color-scheme:dark]`}
    />
  </label>
);

const Raw = ({ raw }: { raw: unknown }) => (
  <p className="min-w-0 break-all text-sm text-white/70">
    Only in YAML: <code>{typeof raw === "string" ? raw : JSON.stringify(raw)}</code>
  </p>
);

const PickHouse = ({
  label,
  mode,
  onChange,
}: {
  label: string;
  mode: HouseMode;
  onChange: (mode: HouseMode) => void;
}) => (
  <Pick
    label={label}
    value={mode}
    options={MODES.map(([value, text]) => [value, text])}
    onChange={(value) => onChange(value as HouseMode)}
  />
);

const PickScene = ({
  scene,
  scenes,
  onChange,
}: {
  scene: string;
  scenes: Scene[];
  onChange: (scene: string) => void;
}) => (
  <Pick
    label="Scene"
    value={scene}
    options={scenes.map(({ config }) => [config.id, config.name])}
    onChange={onChange}
  />
);

/** Something a device reports. Tells which kind of value it has, too. */
function PickSource({
  subject,
  sources,
  onChange,
}: {
  subject: string;
  sources: Source[];
  onChange: (subject: string, value: Plain) => void;
}) {
  return (
    <Pick
      label="What"
      value={subject}
      options={sources.map((s) => [s.subject, s.label])}
      onChange={(picked) => {
        const now = sources.find((s) => s.subject === picked)?.value;
        onChange(picked, typeof now === "number" || typeof now === "string" ? now : true);
      }}
    />
  );
}

/** A value of the kind that `value` is. */
function PickValue({ value, onChange }: { value: Plain; onChange: (value: Plain) => void }) {
  if (typeof value === "number") {
    return (
      <NumberField
        label="Value"
        min={-1e6}
        max={1e6}
        step={0.1}
        value={value}
        onChange={onChange}
      />
    );
  }
  if (typeof value === "string") return <Text label="Value" value={value} onChange={onChange} />;
  return (
    <Pick
      label="Value"
      value={String(value)}
      options={[
        ["true", "Yes / on"],
        ["false", "No / off"],
      ]}
      onChange={(v) => onChange(v === "true")}
    />
  );
}

function Trigger({
  row,
  parts,
  onChange,
}: {
  row: TriggerForm;
  parts: Parts;
  onChange: (row: TriggerForm) => void;
}) {
  switch (row.kind) {
    case "value": {
      const number = typeof row.value === "number";
      return (
        <>
          <PickSource
            subject={row.subject}
            sources={parts.sources}
            onChange={(subject, value) =>
              onChange({
                ...row,
                subject,
                value,
                test: typeof value === "number" ? "above" : "is",
              })
            }
          />
          <Pick
            label="Starts when it"
            value={row.test}
            options={[
              ...(number
                ? ([
                    ["above", "Goes above"],
                    ["below", "Goes below"],
                  ] as [string, string][])
                : []),
              ["is", "Becomes"],
              ["changes", "Changes at all"],
            ]}
            onChange={(test) => onChange({ ...row, test: test as typeof row.test })}
          />
          {row.test !== "changes" && (
            <>
              <PickValue value={row.value} onChange={(value) => onChange({ ...row, value })} />
              <NumberField
                label="And stays so (minutes)"
                min={0}
                max={10080}
                step={0.5}
                value={row.minutes}
                onChange={(minutes) => onChange({ ...row, minutes })}
              />
            </>
          )}
        </>
      );
    }
    case "event":
      return (
        <>
          <PickSource
            subject={row.subject}
            sources={parts.sources}
            onChange={(subject) => onChange({ ...row, subject })}
          />
          <Text
            label="Which press (empty: any)"
            value={row.value}
            onChange={(value) => onChange({ ...row, value })}
          />
        </>
      );
    case "time":
      return (
        <>
          <Time label="At" value={row.at} onChange={(at) => onChange({ ...row, at })} />
          <Days days={row.days} onChange={(days) => onChange({ ...row, days })} />
        </>
      );
    case "sun":
      return (
        <>
          <Pick
            label="At"
            value={row.event}
            options={[
              ["sunrise", "Sunrise"],
              ["sunset", "Sunset"],
            ]}
            onChange={(event) => onChange({ ...row, event: event as typeof row.event })}
          />
          <NumberField
            label="Minutes after (minus: before)"
            min={-720}
            max={720}
            value={row.minutes}
            onChange={(minutes) => onChange({ ...row, minutes })}
          />
        </>
      );
    case "scene":
      return (
        <PickScene
          scene={row.scene}
          scenes={parts.scenes}
          onChange={(scene) => onChange({ ...row, scene })}
        />
      );
    case "house":
      return (
        <PickHouse
          label="The house changes to"
          mode={row.mode}
          onChange={(mode) => onChange({ ...row, mode })}
        />
      );
    case "other":
      return <Raw raw={row.raw} />;
  }
}

/** None chosen is every day. */
const Days = ({ days, onChange }: { days: string[]; onChange: (days: string[]) => void }) => (
  <fieldset>
    <legend className="text-sm text-white/70">{days.length === 0 ? "Every day" : "Only on"}</legend>
    <div className="mt-1 flex flex-wrap gap-1">
      {DAYS.map((day) => (
        <button
          key={day}
          type="button"
          aria-pressed={days.includes(day)}
          onClick={() =>
            // In the week's order, whichever is pressed first.
            onChange(DAYS.filter((d) => days.includes(d) !== (d === day)))
          }
          className={`h-11 w-11 rounded-lg border text-sm capitalize ${
            days.includes(day) ? "border-emerald-500 bg-emerald-700" : "border-white/30"
          }`}
        >
          {day}
        </button>
      ))}
    </div>
  </fieldset>
);

function Conditions({
  rows,
  parts,
  onChange,
}: {
  rows: ConditionForm[];
  parts: Parts;
  onChange: (rows: ConditionForm[]) => void;
}) {
  const first = parts.sources[0];
  const value = (first?.value ?? true) as Plain;
  const kinds: Record<string, ConditionForm> = {
    "A device": {
      kind: "value",
      subject: first?.subject ?? "",
      op: typeof value === "number" ? ">" : "==",
      value,
    },
    "The time": { kind: "time", from: "07:00", to: "23:00" },
    "Light or dark outside": { kind: "sun", dark: true },
    "The house": { kind: "house", is: true, mode: "home" },
    "An expression": { kind: "expression", text: "" },
  };
  return (
    <>
      <Rows
        rows={rows}
        name="condition"
        onChange={onChange}
        render={(row, change) => <Condition row={row} parts={parts} onChange={change} />}
      />
      <Add label="Add a condition" kinds={kinds} onAdd={(c) => onChange([...rows, c])} />
    </>
  );
}

function Condition({
  row,
  parts,
  onChange,
}: {
  row: ConditionForm;
  parts: Parts;
  onChange: (row: ConditionForm) => void;
}) {
  switch (row.kind) {
    case "value":
      return (
        <>
          <PickSource
            subject={row.subject}
            sources={parts.sources}
            onChange={(subject, value) =>
              onChange({ ...row, subject, value, op: typeof value === "number" ? ">" : "==" })
            }
          />
          <Pick
            label="Is"
            value={row.op}
            options={[
              ...(typeof row.value === "number"
                ? ([
                    [">", "Above"],
                    ["<", "Below"],
                  ] as [string, string][])
                : []),
              ["==", "Exactly"],
              ["!=", "Not"],
            ]}
            onChange={(op) => onChange({ ...row, op: op as typeof row.op })}
          />
          <PickValue value={row.value} onChange={(value) => onChange({ ...row, value })} />
        </>
      );
    case "time":
      return (
        <>
          <Time label="From" value={row.from} onChange={(from) => onChange({ ...row, from })} />
          <Time label="Until" value={row.to} onChange={(to) => onChange({ ...row, to })} />
        </>
      );
    case "sun":
      return (
        <Pick
          label="Outside it is"
          value={row.dark ? "dark" : "light"}
          options={[
            ["dark", "Dark"],
            ["light", "Light"],
          ]}
          onChange={(v) => onChange({ ...row, dark: v === "dark" })}
        />
      );
    case "house":
      return (
        <>
          <Pick
            label="The house is"
            value={row.is ? "is" : "not"}
            options={[
              ["is", "Set to"],
              ["not", "Not set to"],
            ]}
            onChange={(v) => onChange({ ...row, is: v === "is" })}
          />
          <PickHouse label="Mode" mode={row.mode} onChange={(mode) => onChange({ ...row, mode })} />
        </>
      );
    case "expression":
      return (
        <Text
          label="Expression (CEL)"
          value={row.text}
          onChange={(text) => onChange({ ...row, text })}
        />
      );
  }
}

function Action({
  row,
  parts,
  onChange,
}: {
  row: ActionForm;
  parts: Parts;
  onChange: (row: ActionForm) => void;
}) {
  switch (row.kind) {
    case "light":
      return (
        <>
          <Pick
            label="Light"
            value={row.target}
            options={parts.lamps.map((l) => [l.ref, l.label])}
            onChange={(target) => onChange({ ...row, target })}
          />
          <Pick
            label="Turn it"
            value={!row.on ? "off" : row.brightness === null ? "on" : "level"}
            options={[
              ["on", "On"],
              ["level", "On, at a brightness"],
              ["off", "Off"],
            ]}
            onChange={(v) => {
              const brightness = v === "level" ? (row.brightness ?? 50) : null;
              const changed = { ...row, on: v !== "off", brightness };
              // A light that is off has no colour.
              if (v === "off") delete changed.color;
              onChange(changed);
            }}
          />
          {row.on && row.brightness !== null && (
            <NumberField
              label="Percent"
              min={1}
              max={100}
              value={row.brightness}
              onChange={(brightness) => onChange({ ...row, brightness })}
            />
          )}
          {row.on && row.color !== undefined && (
            <p className="text-sm text-white/60">In the colour set in YAML.</p>
          )}
        </>
      );
    case "scene":
      return (
        <PickScene
          scene={row.scene}
          scenes={parts.scenes}
          onChange={(scene) => onChange({ ...row, scene })}
        />
      );
    case "house":
      return (
        <PickHouse
          label="Set the house to"
          mode={row.mode}
          onChange={(mode) => onChange({ ...row, mode })}
        />
      );
    case "wait":
      return (
        <NumberField
          label="Wait (minutes)"
          min={0.1}
          max={1440}
          step={0.1}
          value={row.minutes}
          onChange={(minutes) => onChange({ ...row, minutes })}
        />
      );
    case "require":
      return (
        <div className="w-full space-y-2">
          <p className="text-sm text-white/70">Only go on if</p>
          <Conditions
            rows={row.conditions}
            parts={parts}
            onChange={(conditions) => onChange({ ...row, conditions })}
          />
        </div>
      );
    case "other":
      return <Raw raw={row.raw} />;
  }
}
