import { request } from "./client";

type Json = Record<string, unknown>;

/** A rule as its YAML says it, with an action's tag as its key. */
export interface RuleConfig {
  id?: string;
  name?: string;
  description?: string;
  enabled?: boolean;
  /** Name to subject. Conditions and triggers use the name. */
  inputs?: Record<string, string>;
  triggers: (string | Json)[];
  /** A CEL expression. */
  when?: string;
  fire?: "every_message" | "becomes_true";
  mode?: "restart" | "single" | "queued";
  /** Each has one key: the kind of action. */
  actions: Json[];
  idempotency?: string;
}

export interface Trace {
  first_at: string;
  last_at: string;
  times: number;
  trigger: string;
  outcome: "ran" | "waiting" | "skipped" | "stopped" | "cancelled" | "failed";
  reason: string;
  detail: {
    value?: unknown;
    inputs?: Json;
    time?: string;
    house?: string;
    sun_elevation?: number | null;
    sent?: Json[];
  };
}

export interface Rule {
  id: string;
  yaml: string;
  /** `null` if the file isn't YAML. */
  config: RuleConfig | null;
  /** Goes with a save, so that it can't replace somebody else's change. */
  version: string;
  /** What is wrong with the file. */
  error: string | null;
  status: { last: Trace | null; problems: string[] };
}

/** A rule in one of its two shapes. */
export type RuleSource = { yaml: string } | { config: RuleConfig };

export interface TriedRule {
  yaml: string;
  config: RuleConfig;
  notes: string[];
  result: {
    would_run: boolean;
    reason: string | null;
    detail: Trace["detail"];
    steps: ({ do: string } & Json)[];
  };
}

const path = (id: string) => `/rules/${encodeURIComponent(id)}`;

export const listRules = async () => (await request<{ rules: Rule[] }>("/rules")).rules;

/** `old` is the rule as it was opened; without it, this is a new one. */
export const saveRule = (source: RuleSource, old?: Pick<Rule, "id" | "version">) =>
  request<{ rule: Rule; notes: string[] }>(old ? path(old.id) : "/rules", {
    method: old ? "PUT" : "POST",
    body: JSON.stringify({ ...source, version: old?.version }),
  });

export const setRuleEnabled = (id: string, enabled: boolean) =>
  request<Rule>(`${path(id)}/enabled`, { method: "PUT", body: JSON.stringify({ enabled }) });

export const deleteRule = (id: string) => request<unknown>(path(id), { method: "DELETE" });

/** What the rule would do now. Saves and sends nothing. */
export const tryRule = (source: RuleSource) =>
  request<TriedRule>("/rule-test", { method: "POST", body: JSON.stringify(source) });

export const listTraces = async (id: string) =>
  (await request<{ traces: Trace[] }>(`${path(id)}/traces`)).traces;
