import type { RuleConfig } from "./api/rules";
import type { HouseMode } from "./api/house";
import { fromMinutes, toMinutes } from "./span";

/**
 * A rule as the form shows it. Devices are named by subject; the names that
 * the file gives them are the form's business, not the person's. What the form
 * has no fields for is kept as it is (`other`, `expression`).
 */
export interface RuleForm {
  name: string;
  triggers: TriggerForm[];
  conditions: ConditionForm[];
  actions: ActionForm[];
  mode: NonNullable<RuleConfig["mode"]>;
  /** Run once when the conditions become true, not each time it is woken. */
  once: boolean;
  /** The rule this came from, for everything else in it. */
  base: RuleConfig;
}

export type Plain = string | number | boolean;

export type TriggerForm =
  | {
      kind: "value";
      subject: string;
      test: "changes" | "is" | "above" | "below";
      value: Plain;
      /** How long it must have been so. 0 is at once. */
      minutes: number;
    }
  | { kind: "event"; subject: string; value: string }
  | { kind: "time"; at: string; days: string[] }
  | { kind: "sun"; event: "sunrise" | "sunset"; minutes: number }
  | { kind: "scene"; scene: string }
  | { kind: "house"; mode: HouseMode }
  | { kind: "other"; raw: string | Record<string, unknown> };

export type ConditionForm =
  | { kind: "value"; subject: string; op: "==" | "!=" | ">" | "<"; value: Plain }
  | { kind: "time"; from: string; to: string }
  | { kind: "sun"; dark: boolean }
  | { kind: "house"; is: boolean; mode: HouseMode }
  | { kind: "expression"; text: string };

export type ActionForm =
  | {
      kind: "light";
      target: string;
      on: boolean;
      brightness: number | null;
      /** Shown, but only made in YAML or a scene. */
      color?: unknown;
      transition?: unknown;
    }
  | { kind: "scene"; scene: string }
  | { kind: "house"; mode: HouseMode }
  | { kind: "wait"; minutes: number }
  | { kind: "require"; conditions: ConditionForm[] }
  | { kind: "other"; raw: Record<string, unknown> };

export const DAYS = ["mon", "tue", "wed", "thu", "fri", "sat", "sun"];

/** The sun is this low when it gets dark indoors. Same as for room light. */
const DARK_BELOW = 3;

export const emptyRule = (): RuleForm => ({
  name: "",
  triggers: [],
  conditions: [],
  actions: [],
  mode: "restart",
  once: false,
  base: { triggers: [], actions: [] },
});

/** A comment can't survive the form. May see one in a text; that's harmless. */
export const hasComments = (yaml: string) => /(^|\s)#/m.test(yaml);

const plain = (v: unknown): v is Plain => ["string", "number", "boolean"].includes(typeof v);
const onlyKeys = (o: object, keys: string[]) => Object.keys(o).every((k) => keys.includes(k));

// ------------------------------------------------------- file to form

export function toForm(rule: RuleConfig): RuleForm {
  const inputs = rule.inputs ?? {};
  return {
    name: rule.name ?? "",
    triggers: rule.triggers.map((t) => readTrigger(t, inputs)),
    conditions: readConditions(rule.when ?? "true", inputs),
    actions: rule.actions.map((a) => readAction(a, inputs)),
    mode: rule.mode ?? "restart",
    once: rule.fire === "becomes_true",
    base: rule,
  };
}

function readTrigger(raw: string | Record<string, unknown>, inputs: Record<string, string>) {
  const other: TriggerForm = { kind: "other", raw };
  if (typeof raw === "string") return other;
  const read = (): TriggerForm | undefined => {
    const subject = inputs[String(raw.state ?? raw.event)];
    if ("state" in raw && subject) {
      const tests = (["to", "above", "below"] as const).filter((k) => raw[k] !== undefined);
      if (tests.length > 1 || !onlyKeys(raw, ["state", "to", "above", "below", "for"])) return;
      const test = tests[0];
      const value = test ? raw[test] : true;
      if (!plain(value)) return;
      return {
        kind: "value",
        subject,
        test: test === "to" ? "is" : (test ?? "changes"),
        value,
        minutes: toMinutes(String(raw.for ?? "")),
      };
    }
    if ("event" in raw && subject && (raw.value === undefined || typeof raw.value === "string")) {
      return { kind: "event", subject, value: raw.value ?? "" };
    }
    if (typeof raw.at === "string" && /^\d\d:\d\d$/.test(raw.at)) {
      return { kind: "time", at: raw.at, days: (raw.days as string[]) ?? [] };
    }
    if (raw.sun === "sunrise" || raw.sun === "sunset") {
      const offset = String(raw.offset ?? "");
      const minutes = toMinutes(offset) * (offset.startsWith("-") ? -1 : 1);
      return { kind: "sun", event: raw.sun, minutes };
    }
    if (typeof raw.scene === "string") return { kind: "scene", scene: raw.scene };
    if (raw.house) return { kind: "house", mode: raw.house as HouseMode };
    return;
  };
  return read() ?? other;
}

function readAction(raw: Record<string, unknown>, inputs: Record<string, string>): ActionForm {
  const [kind, value] = Object.entries(raw)[0] ?? [];
  if (kind === "light") {
    const { target, on, brightness, color, transition } = value as Record<string, unknown>;
    return {
      kind,
      target: String(target),
      on: on !== false,
      brightness: typeof brightness === "number" ? brightness : null,
      color,
      transition,
    };
  }
  if (kind === "scene") return { kind, scene: String(value) };
  if (kind === "house") return { kind, mode: value as HouseMode };
  if (kind === "wait") return { kind, minutes: toMinutes(String(value)) };
  if (kind === "require") return { kind, conditions: readConditions(String(value), inputs) };
  return { kind: "other", raw };
}

/** Split on an operator that isn't inside brackets or quotes. */
function splitTop(text: string, operator: string): string[] {
  const parts = [""];
  let depth = 0;
  let quote = "";
  for (let i = 0; i < text.length; i++) {
    const c = text[i]!;
    if (quote) {
      if (c === "\\") {
        parts[parts.length - 1] += c + (text[++i] ?? "");
        continue;
      }
      if (c === quote) quote = "";
    } else if (c === "'" || c === '"') quote = c;
    else if ("([{".includes(c)) depth++;
    else if (")]}".includes(c)) depth--;
    else if (depth === 0 && text.startsWith(operator, i)) {
      parts.push("");
      i += operator.length - 1;
      continue;
    }
    parts[parts.length - 1] += c;
  }
  return parts;
}

const isLoose = (cel: string) => ["||", "?"].some((op) => splitTop(cel, op).length > 1);

export function readConditions(cel: string, inputs: Record<string, string>): ConditionForm[] {
  const text = cel.trim();
  if (text === "true") return [];
  if (isLoose(text)) return [{ kind: "expression", text }];
  return splitTop(text, "&&").map((part) => readCondition(part.trim(), inputs));
}

const NOW = "now.hour * 60 + now.minute";
const clock = (minutes: number) =>
  [Math.floor(minutes / 60), minutes % 60].map((n) => String(n).padStart(2, "0")).join(":");
const minuteOf = (time: string) => Number(time.slice(0, 2)) * 60 + Number(time.slice(3, 5));
const between = (from: number, to: number) =>
  `(${NOW} >= ${from} ${from <= to ? "&&" : "||"} ${NOW} < ${to})`;

function readCondition(text: string, inputs: Record<string, string>): ConditionForm {
  const expression: ConditionForm = { kind: "expression", text };
  const time = /^\(now\.hour \* 60 \+ now\.minute >= (\d+) .* < (\d+)\)$/.exec(text);
  if (time) {
    const [from, to] = [Number(time[1]), Number(time[2])];
    return text === between(from, to)
      ? { kind: "time", from: clock(from), to: clock(to) }
      : expression;
  }
  if (text === `sun.elevation < ${DARK_BELOW}`) return { kind: "sun", dark: true };
  if (text === `sun.elevation >= ${DARK_BELOW}`) return { kind: "sun", dark: false };
  const house = /^house\.mode ([!=])= (["'])(home|away|night)\2$/.exec(text);
  if (house) return { kind: "house", is: house[1] === "=", mode: house[3] as HouseMode };
  const value =
    /^([a-z][a-z0-9_]*)\.value (==|!=|>|<) (true|false|-?\d+(?:\.\d+)?|"[^"\\]*"|'[^'\\]*')$/.exec(
      text,
    );
  const subject = value && inputs[value[1]!];
  if (!subject) return expression;
  const literal = value[3]!;
  return {
    kind: "value",
    subject,
    op: value[2] as "==",
    value: /^["']/.test(literal) ? literal.slice(1, -1) : (JSON.parse(literal) as Plain),
  };
}

// ------------------------------------------------------- form to file

export function toConfig(form: RuleForm): RuleConfig {
  const { base } = form;
  const names = new Names(base.inputs ?? {});
  const when = writeConditions(form.conditions, names);
  const triggers = form.triggers.map((t) => writeTrigger(t, names));
  const actions = form.actions.map((a) => writeAction(a, names));
  const rest = { ...base };
  for (const key of ["when", "fire", "mode", "inputs"] as const) delete rest[key];
  const inputs = names.used([when, ...triggers, ...actions]);
  return {
    ...rest,
    name: form.name.trim(),
    ...(Object.keys(inputs).length > 0 && { inputs }),
    triggers,
    ...(when !== "true" && { when }),
    ...(form.once && { fire: "becomes_true" }),
    ...(form.mode !== "restart" && { mode: form.mode }),
    actions,
  };
}

const RESERVED = ["payload", "now", "sun", "house", "true", "false", "null", "in"];

/** Gives subjects the names they had, or new ones. */
class Names {
  private readonly inputs: Record<string, string>;
  constructor(inputs: Record<string, string>) {
    this.inputs = { ...inputs };
  }

  of(subject: string): string {
    const old = Object.entries(this.inputs).find(([, s]) => s === subject);
    if (old) return old[0];
    const words = subject.split(".").slice(2, 4).join("_");
    let base = words.toLowerCase().replace(/[^a-z0-9]+/g, "_");
    if (!/^[a-z]/.test(base) || RESERVED.includes(base)) base = `in_${base}`;
    let name = base;
    for (let n = 2; name in this.inputs; n++) name = `${base}_${n}`;
    this.inputs[name] = subject;
    return name;
  }

  /** Those that `parts` of the rule mention. */
  used(parts: unknown[]): Record<string, string> {
    const text = JSON.stringify(parts);
    return Object.fromEntries(
      Object.entries(this.inputs).filter(([name]) => new RegExp(`\\b${name}\\b`).test(text)),
    );
  }
}

function writeTrigger(t: TriggerForm, names: Names): string | Record<string, unknown> {
  switch (t.kind) {
    case "value": {
      const key = { changes: "", is: "to", above: "above", below: "below" }[t.test];
      return {
        state: names.of(t.subject),
        ...(key && { [key]: t.value }),
        ...(key && t.minutes > 0 && { for: fromMinutes(t.minutes) }),
      };
    }
    case "event":
      return { event: names.of(t.subject), ...(t.value && { value: t.value }) };
    case "time":
      return { at: t.at, ...(t.days.length > 0 && t.days.length < 7 && { days: t.days }) };
    case "sun": {
      const offset = `${t.minutes < 0 ? "-" : ""}${fromMinutes(Math.abs(t.minutes))}`;
      return { sun: t.event, ...(t.minutes !== 0 && { offset }) };
    }
    case "scene":
      return { scene: t.scene };
    case "house":
      return { house: t.mode };
    case "other":
      return t.raw;
  }
}

function writeAction(a: ActionForm, names: Names): Record<string, unknown> {
  switch (a.kind) {
    case "light": {
      const look = {
        ...(a.brightness !== null && { brightness: a.brightness }),
        ...(a.color !== undefined && { color: a.color }),
      };
      const on = Object.keys(look).length > 0 ? look : { on: true };
      return {
        light: {
          target: a.target,
          ...(a.on ? on : { on: false }),
          ...(a.transition !== undefined && { transition: a.transition }),
        },
      };
    }
    case "scene":
      return { scene: a.scene };
    case "house":
      return { house: a.mode };
    case "wait":
      return { wait: fromMinutes(a.minutes) };
    case "require":
      return { require: writeConditions(a.conditions, names) };
    case "other":
      return a.raw;
  }
}

function writeConditions(conditions: ConditionForm[], names: Names): string {
  const parts = conditions
    .map((c) => writeCondition(c, names))
    .filter((text) => text !== "")
    .map((text, _, all) => (all.length > 1 && isLoose(text) ? `(${text})` : text));
  return parts.join(" && ") || "true";
}

function writeCondition(c: ConditionForm, names: Names): string {
  switch (c.kind) {
    case "value":
      return `${names.of(c.subject)}.value ${c.op} ${JSON.stringify(c.value)}`;
    case "time":
      return between(minuteOf(c.from), minuteOf(c.to));
    case "sun":
      return `sun.elevation ${c.dark ? "<" : ">="} ${DARK_BELOW}`;
    case "house":
      return `house.mode ${c.is ? "==" : "!="} "${c.mode}"`;
    case "expression":
      return c.text.trim();
  }
}

/** What someone still has to fill in, if anything. */
export function missing(form: RuleForm): string | null {
  if (!form.name.trim()) return "Give the rule a name.";
  if (form.triggers.length === 0) return "Choose what starts the rule.";
  if (form.actions.length === 0) return "Choose what the rule does.";
  const conditions = [
    ...form.conditions,
    ...form.actions.flatMap((a) => (a.kind === "require" ? a.conditions : [])),
  ];
  const blank =
    [...form.triggers, ...conditions].some((x) => "subject" in x && !x.subject) ||
    [...form.triggers, ...form.actions].some((x) => x.kind === "scene" && !x.scene) ||
    form.actions.some((a) => a.kind === "light" && !a.target);
  if (blank) return "Choose a device or a scene in every line.";
  if (form.actions.some((a) => a.kind === "require" && a.conditions.length === 0)) {
    return "Add a condition to “Only go on if”.";
  }
  return null;
}
