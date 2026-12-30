import { useEffect, useState } from "react";
import { listTraces, type Trace, type TriedRule } from "../api/rules";
import { errorText } from "../live";
import { OUTCOMES } from "../outcomes";
import { card } from "./styles";

const POLL_MS = 5_000;

const clock = (at: string) =>
  new Date(at).toLocaleString([], {
    day: "numeric",
    month: "short",
    hour: "2-digit",
    minute: "2-digit",
    second: "2-digit",
  });

const text = (value: unknown) => (typeof value === "string" ? value : JSON.stringify(value));

/** When the rule ran or didn't, and why. */
export function RuleTraces({ id }: { id: string }) {
  const [traces, setTraces] = useState<Trace[] | null>(null);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    let alive = true;
    const load = () =>
      listTraces(id).then(
        (t) => {
          if (!alive) return;
          setTraces(t);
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
  }, [id]);

  return (
    <section className={`${card} space-y-3`}>
      <h3 className="text-lg font-medium">Why?</h3>
      {error && <p className="text-sm text-amber-400">Could not load this ({error}).</p>}
      {traces?.length === 0 && (
        <p className="text-white/60">Nothing has started this rule since it was made.</p>
      )}
      <ul className="space-y-2">
        {traces?.map((t) => (
          <li key={`${t.first_at} ${t.outcome} ${t.trigger}`}>
            <details className="rounded-lg border border-white/10 p-3">
              <summary className="cursor-pointer">
                <span className={t.outcome === "failed" ? "text-amber-400" : ""}>
                  {OUTCOMES[t.outcome]}
                </span>{" "}
                <span className="text-sm text-white/60">
                  {clock(t.last_at)}
                  {t.times > 1 && `, and ${t.times - 1} times before that`}
                </span>
                {t.reason && <span className="block text-sm text-white/70">{t.reason}</span>}
              </summary>
              <div className="mt-2 space-y-1 text-sm">
                {t.trigger && <p>Started by: {t.trigger}</p>}
                <Seen detail={t.detail} />
                {t.detail.sent && t.detail.sent.length > 0 && (
                  <>
                    <p>Sent:</p>
                    <ul className="list-disc space-y-1 pl-5">
                      {t.detail.sent.map((s, i) => (
                        <li key={i} className="break-all text-white/70">
                          <code>
                            {"subject" in s ? `${text(s.subject)} ${text(s.payload)}` : text(s)}
                          </code>
                        </li>
                      ))}
                    </ul>
                  </>
                )}
              </div>
            </details>
          </li>
        ))}
      </ul>
    </section>
  );
}

/** What the conditions looked at. */
function Seen({ detail }: { detail: Trace["detail"] }) {
  const seen = [
    ...Object.entries(detail.inputs ?? {}),
    ["time", detail.time],
    ["house", detail.house],
    ["sun", detail.sun_elevation === null ? undefined : `${detail.sun_elevation}\u00b0`],
  ].filter(([, v]) => v !== undefined);
  if (detail.time === undefined) return null;
  return <p className="text-white/70">Saw: {seen.map(([k, v]) => `${k} ${text(v)}`).join(", ")}</p>;
}

/** What a test of a rule came to. */
export function TestResult({
  tried,
  label,
}: {
  tried: TriedRule;
  /** The name of a lamp. */
  label: (target: string) => string;
}) {
  const { result, notes } = tried;
  return (
    <section className={`${card} space-y-2`} aria-label="Test result">
      <h3 className="text-lg font-medium">
        {result.would_run ? "It would run now" : "It would not run now"}
      </h3>
      {result.reason && <p>{result.reason}</p>}
      <div className="text-sm">
        <Seen detail={result.detail} />
      </div>
      <p className="text-sm text-white/60">
        {result.would_run ? "Nothing was sent. It would:" : "When it runs, it will:"}
      </p>
      <ol className="list-decimal space-y-1 pl-5 text-sm">
        {result.steps.map((step, i) => (
          <li key={i}>{describe(step, label)}</li>
        ))}
      </ol>
      {notes.map((note) => (
        <p key={note} className="text-sm text-amber-400">
          {note}
        </p>
      ))}
    </section>
  );
}

function describe(step: TriedRule["result"]["steps"][number], label: (target: string) => string) {
  switch (step.do) {
    case "light": {
      const look = step.value as { on: boolean; brightness?: number };
      const how = !look.on ? "off" : look.brightness ? `on at ${look.brightness} %` : "on";
      return `Turn ${label(String(step.target))} ${how}`;
    }
    case "scene":
      return `Start the scene ${String(step.scene)}`;
    case "house":
      return `Set the house to ${String(step.mode)}`;
    case "wait":
      return `Wait ${String(step.span)}`;
    case "require": {
      const stops = step.stops_now ? `. Now that would stop it: ${String(step.stops_now)}` : "";
      return `Go on only if ${String(step.condition)}${stops}`;
    }
    case "log":
      return `Write in the log: ${String(step.message)}`;
    default:
      return `Send ${text(step.payload)} to ${String(step.subject)}`;
  }
}
