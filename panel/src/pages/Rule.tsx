import { useEffect, useState } from "react";
import { Link, useNavigate, useParams } from "react-router-dom";
import {
  deleteRule,
  listRules,
  saveRule,
  tryRule,
  type Rule as RuleInfo,
  type TriedRule,
} from "../api/rules";
import { RuleForm, type Parts } from "../components/RuleForm";
import { RuleTraces, TestResult } from "../components/RuleTraces";
import { button, card, quietButton } from "../components/styles";
import { lampsIn } from "../lamps";
import { deviceName, errorText, useLiveDevices } from "../live";
import {
  emptyRule,
  hasComments,
  missing,
  toConfig,
  toForm,
  type RuleForm as Form,
} from "../ruleForm";
import { useAdmin } from "../useAdmin";
import { useHouse } from "../useHouse";

/** One rule, or a new one: its editor, a test of it, and what it has done. */
export default function Rule() {
  const { id } = useParams<{ id: string }>();
  const [rule, setRule] = useState<RuleInfo | null | undefined>(id ? undefined : null);
  const [error, setError] = useState<string | null>(null);
  const admin = useAdmin();
  /** Makes a fresh editor for a rule that was loaded again. */
  const [round, setRound] = useState(0);

  useEffect(() => {
    if (!id) return;
    let alive = true;
    setRule(undefined);
    listRules().then(
      (rules) => alive && setRule(rules.find((r) => r.id === id) ?? null),
      (e: unknown) => alive && setError(errorText(e)),
    );
    return () => {
      alive = false;
    };
  }, [id, round]);

  if (error) return <p className="text-sm text-amber-400">Could not load the rule ({error}).</p>;
  if (rule === undefined) return <p className="text-white/60">Loading&hellip;</p>;
  if (id && rule === null) {
    return (
      <p>
        There is no such rule.{" "}
        <Link to="/rules" className="underline">
          All rules
        </Link>
      </p>
    );
  }
  return (
    <section className="space-y-6">
      <h2 className="text-2xl font-semibold">{rule ? rule.config?.name || rule.id : "New rule"}</h2>
      {rule?.config?.description && <p className="text-white/60">{rule.config.description}</p>}
      {rule?.error && (
        <p className="text-sm text-amber-400">This file has an error: {rule.error}</p>
      )}
      {admin ? (
        <Editor
          key={`${id ?? ""} ${round}`}
          rule={rule}
          onReload={() => setRound((r) => r + 1)}
          onSaved={setRule}
        />
      ) : (
        <>
          <p className="text-white/60">Only an administrator can change rules.</p>
          {rule && <pre className={`${card} overflow-x-auto text-sm`}>{rule.yaml}</pre>}
        </>
      )}
      {rule && <RuleTraces id={rule.id} />}
    </section>
  );
}

function Editor({
  rule,
  onReload,
  onSaved,
}: {
  rule: RuleInfo | null;
  onReload: () => void;
  onSaved: (rule: RuleInfo) => void;
}) {
  const { devices, valuesOf } = useLiveDevices();
  const { house } = useHouse();
  // A file with an error may lack what the form counts on.
  const [form, setForm] = useState<Form | null>(() => {
    if (!rule) return emptyRule();
    return rule.config && !rule.error && !hasComments(rule.yaml) ? toForm(rule.config) : null;
  });
  const [yaml, setYaml] = useState(rule?.yaml ?? "");
  const [tried, setTried] = useState<TriedRule | null>(null);
  const [message, setMessage] = useState<string | null>(null);
  const [notes, setNotes] = useState<string[]>([]);
  const [busy, setBusy] = useState(false);
  const [confirming, setConfirming] = useState(false);
  const navigate = useNavigate();

  const parts: Parts = {
    lamps: lampsIn(devices, valuesOf),
    scenes: house?.scenes ?? [],
    sources: devices
      .flatMap((d) =>
        Object.entries(valuesOf(d) ?? {}).map(([entity, { subject, value }]) => ({
          subject,
          value,
          label: `${deviceName(d)}: ${entity.replaceAll("_", " ")}`,
        })),
      )
      .sort((a, b) => a.label.localeCompare(b.label)),
  };

  /** Do one thing at a time, and say what went wrong. */
  const run = async (what: string, action: () => Promise<void>) => {
    const incomplete = form && what !== "delete" ? missing(form) : null;
    if (incomplete) {
      setMessage(incomplete);
      return;
    }
    setBusy(true);
    setMessage(null);
    setNotes([]);
    setTried(null);
    try {
      await action();
    } catch (e) {
      setMessage(`Could not ${what} (${errorText(e)})`);
    } finally {
      setBusy(false);
    }
  };
  const source = () => (form ? { config: toConfig(form) } : { yaml });

  const save = () =>
    run("save", async () => {
      const saved = await saveRule(source(), rule ?? undefined);
      if (!rule) {
        navigate(`/rules/${encodeURIComponent(saved.rule.id)}`, { replace: true });
        return;
      }
      setMessage("Saved. It is in use now.");
      setNotes(saved.notes);
      setYaml(saved.rule.yaml);
      onSaved(saved.rule);
      if (form && saved.rule.config) setForm(toForm(saved.rule.config));
    });
  const test = () => run("test", async () => setTried(await tryRule(source())));
  const toYaml = () =>
    run("show the YAML", async () => {
      setYaml((await tryRule(source())).yaml);
      setForm(null);
    });
  const backToForm = () =>
    run("show the form", async () => {
      if (hasComments(yaml)) throw new Error("the form can't keep the comments");
      setForm(toForm((await tryRule({ yaml })).config));
    });
  const remove = () =>
    run("delete", async () => {
      await deleteRule(rule!.id);
      navigate("/rules");
    });

  return (
    <form
      className="space-y-4"
      onSubmit={(e) => {
        e.preventDefault();
        void save();
      }}
    >
      {form ? (
        <RuleForm form={form} parts={parts} onChange={setForm} />
      ) : (
        <label className="block text-sm text-white/70">
          YAML
          <textarea
            value={yaml}
            onChange={(e) => setYaml(e.target.value)}
            rows={Math.min(30, Math.max(12, yaml.split("\n").length + 1))}
            spellCheck={false}
            autoCapitalize="off"
            className="mt-1 block w-full rounded-lg border border-white/30 bg-slate-900 p-3 font-mono text-sm text-white"
          />
        </label>
      )}
      {!form && rule && hasComments(rule.yaml) && (
        <p className="text-sm text-white/60">
          Shown as YAML, because the form can&rsquo;t keep the comments in it.
        </p>
      )}
      <div className="flex flex-wrap items-center gap-3">
        <button type="submit" disabled={busy} className={button}>
          Save
        </button>
        <button type="button" disabled={busy} className={quietButton} onClick={() => void test()}>
          Test
        </button>
        <button
          type="button"
          disabled={busy}
          className={quietButton}
          onClick={() => void (form ? toYaml() : backToForm())}
        >
          {form ? "Edit as YAML" : "Edit as a form"}
        </button>
        {rule && (
          <button type="button" disabled={busy} className={quietButton} onClick={onReload}>
            Undo changes
          </button>
        )}
        {rule && (
          <button
            type="button"
            disabled={busy}
            className={quietButton}
            onClick={() => (confirming ? void remove() : setConfirming(true))}
          >
            {confirming ? "Really delete it?" : "Delete"}
          </button>
        )}
      </div>
      <div role="status" className="space-y-1 text-sm text-amber-400">
        {message && <p>{message}</p>}
        {notes.map((note) => (
          <p key={note}>{note}. The latest one wins.</p>
        ))}
      </div>
      {tried && (
        <TestResult
          tried={tried}
          label={(ref) => parts.lamps.find((l) => l.ref === ref)?.label ?? ref}
        />
      )}
    </form>
  );
}
