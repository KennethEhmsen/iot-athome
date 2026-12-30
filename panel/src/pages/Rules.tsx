import { useCallback, useEffect, useState } from "react";
import { Link } from "react-router-dom";
import { listRules, setRuleEnabled, type Rule } from "../api/rules";
import { button, card } from "../components/styles";
import { errorText } from "../live";
import { OUTCOMES } from "../outcomes";
import { useAdmin } from "../useAdmin";

const POLL_MS = 5_000;

export default function Rules() {
  const [rules, setRules] = useState<Rule[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [failed, setFailed] = useState<string | null>(null);
  const [saving, setSaving] = useState<string | null>(null);
  const admin = useAdmin();

  const load = useCallback(
    () =>
      listRules().then(
        (r) => {
          setRules(r);
          setError(null);
        },
        (e: unknown) => setError(errorText(e)),
      ),
    [],
  );
  useEffect(() => {
    void load();
    const timer = setInterval(() => void load(), POLL_MS);
    return () => clearInterval(timer);
  }, [load]);

  const toggle = async (rule: Rule) => {
    setSaving(rule.id);
    setFailed(null);
    try {
      const changed = await setRuleEnabled(rule.id, !isOn(rule));
      setRules((all) => all && all.map((r) => (r.id === rule.id ? changed : r)));
    } catch (e) {
      setFailed(`Could not change ${nameOf(rule)} (${errorText(e)})`);
    } finally {
      setSaving(null);
    }
  };

  return (
    <section className="space-y-6">
      <div className="flex items-center gap-3">
        <h2 className="mr-auto text-2xl font-semibold">Rules</h2>
        {admin && (
          <Link to="/new-rule" className={`${button} flex items-center`}>
            New rule
          </Link>
        )}
      </div>
      {error && <p className="text-sm text-amber-400">Could not load rules ({error}).</p>}
      {!error && !rules && <p className="text-white/60">Loading&hellip;</p>}
      {rules?.length === 0 && (
        <p className="text-white/60">
          No rules yet. A rule does something by itself, for example turns off a forgotten lamp.
        </p>
      )}
      <p role="status" className="text-sm text-amber-400 empty:hidden">
        {failed}
      </p>
      <ul className="space-y-2">
        {rules?.map((rule) => (
          <li key={rule.id} className={`${card} flex items-start gap-3`}>
            <Link to={`/rules/${encodeURIComponent(rule.id)}`} className="min-w-0 flex-1">
              <span className="block font-medium">{nameOf(rule)}</span>
              <LastRun rule={rule} />
              {rule.error && (
                <span className="block break-words text-sm text-amber-400">
                  The file has an error,{" "}
                  {rule.config ? "so changes to it are not used" : "so it is not used"}:{" "}
                  {rule.error}
                </span>
              )}
              {rule.status.problems.map((p) => (
                <span key={p} className="block break-words text-sm text-amber-400">
                  {p}
                </span>
              ))}
            </Link>
            {rule.config && (
              <label className="flex min-h-11 items-center gap-2 text-sm text-white/70">
                {isOn(rule) !== (saving === rule.id) ? "On" : "Off"}
                <input
                  type="checkbox"
                  className="h-5 w-5 accent-emerald-600"
                  aria-label={`${nameOf(rule)} is on`}
                  checked={isOn(rule) !== (saving === rule.id)}
                  disabled={!admin || saving !== null}
                  onChange={() => void toggle(rule)}
                />
              </label>
            )}
          </li>
        ))}
      </ul>
    </section>
  );
}

const isOn = (rule: Rule) => rule.config?.enabled !== false;

const nameOf = (rule: Rule) => rule.config?.name || rule.id;

function LastRun({ rule }: { rule: Rule }) {
  const { last } = rule.status;
  if (!last) return <span className="block text-sm text-white/60">Has not run yet</span>;
  const at = new Date(last.last_at).toLocaleString([], {
    day: "numeric",
    month: "short",
    hour: "2-digit",
    minute: "2-digit",
  });
  return (
    <span
      className={`block text-sm ${last.outcome === "failed" ? "text-amber-400" : "text-white/60"}`}
    >
      {OUTCOMES[last.outcome]} {at}
      {last.outcome === "failed" && `: ${last.reason}`}
    </span>
  );
}
