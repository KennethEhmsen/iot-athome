//! `iotctl rule …` — add, list, delete, trace, test (M3 W2.3).
//!
//! The CLI surface for the automation engine. Rules live on disk as
//! YAML files in `<rules_dir>/<id>.yaml`; `add` validates + copies a
//! file in, `list` enumerates installed rules, `delete` removes one,
//! `trace` shows what the engine did with one,
//! and `test` dry-runs a rule against a synthetic payload without
//! touching the bus — the fastest way to iterate on a rule's `when`
//! expression.

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{anyhow, bail, Context as _, Result};
use chrono::{Local, NaiveTime};
use clap::Subcommand;

use iot_automation::expr::{self, Vars};
use iot_automation::rule::{Fire, RawAction, Rule, Trigger};
use iot_automation::scene::HouseMode;
use iot_automation::store::Store;
use iot_automation::template::interpolate;

/// Default rules directory. Kept in sync with the automation engine's
/// own default — both services read the same path.
pub const DEFAULT_RULES_DIR: &str = "/var/lib/iotathome/rules";

#[derive(Debug, Subcommand)]
pub enum RuleCmd {
    /// Validate a rule YAML file and copy it into the rules directory.
    Add {
        /// Path to the source YAML file.
        path: PathBuf,
        #[arg(long, env = "IOT_RULES_DIR", default_value = DEFAULT_RULES_DIR)]
        rules_dir: PathBuf,
        /// Replace an already-installed rule with the same id.
        #[arg(long)]
        force: bool,
    },
    /// List installed rules with their triggers + action counts.
    List {
        #[arg(long, env = "IOT_RULES_DIR", default_value = DEFAULT_RULES_DIR)]
        rules_dir: PathBuf,
    },
    /// Remove an installed rule by id.
    Delete {
        /// Rule id (matches `id` in the YAML).
        id: String,
        #[arg(long, env = "IOT_RULES_DIR", default_value = DEFAULT_RULES_DIR)]
        rules_dir: PathBuf,
    },
    /// Show the latest times the engine ran a rule, or chose not to, and why.
    Trace {
        id: String,
        /// The engine's `automation_db`.
        #[arg(long, env = "IOT_AUTOMATION_DB", default_value = "var/automation.db")]
        db: PathBuf,
        #[arg(long, default_value_t = 20)]
        limit: u16,
    },
    /// Dry-run a rule against a synthetic `(subject, payload)` without
    /// touching the bus. Prints whether the `when` expression
    /// evaluates true and what actions the rule would have emitted.
    Test {
        /// Path to the rule YAML file.
        rule: PathBuf,
        /// Trigger subject to simulate. Defaults to the subject of the
        /// rule's first trigger. Clock and sun triggers have none.
        #[arg(long)]
        subject: Option<String>,
        /// Inline JSON payload. Accepts either raw JSON
        /// (`--payload '{"value":25}'`) or `@path/to/file.json`.
        #[arg(long, default_value = "{}")]
        payload: String,
        /// Last known payload of each input, by name:
        /// `--inputs '{"daylight":{"value":true}}'`, or `@file.json`.
        #[arg(long, default_value = "{}")]
        inputs: String,
        /// Time of day for `now`, as HH:MM. Defaults to the current time.
        #[arg(long, value_parser = parse_time)]
        time: Option<NaiveTime>,
        /// Degrees above the horizon, for `sun.elevation`.
        #[arg(long, allow_negative_numbers = true)]
        sun_elevation: Option<f64>,
        /// home, away or night, for `house.mode`.
        #[arg(long, default_value = "home")]
        house: HouseMode,
    },
}

pub async fn run(cmd: &RuleCmd) -> Result<()> {
    match cmd {
        RuleCmd::Add {
            path,
            rules_dir,
            force,
        } => add(path, rules_dir, *force),
        RuleCmd::List { rules_dir } => list(rules_dir),
        RuleCmd::Delete { id, rules_dir } => delete(id, rules_dir),
        RuleCmd::Test {
            rule,
            subject,
            payload,
            inputs,
            time,
            sun_elevation,
            house,
        } => test(
            rule,
            subject.as_deref(),
            payload,
            inputs,
            *time,
            *sun_elevation,
            *house,
        ),
        RuleCmd::Trace { id, db, limit } => trace(id, db, *limit).await,
    }
}

// ------------------------------------------------------------- add

fn add(src: &Path, rules_dir: &Path, force: bool) -> Result<()> {
    // Validate by *compiling* via the same parser the engine uses —
    // catches expression errors + structural violations before the
    // file lands in the live rules directory.
    let rule =
        Rule::from_file(src).with_context(|| format!("compile rule from {}", src.display()))?;
    let dest = rules_dir.join(format!("{}.yaml", rule.id));
    if dest.exists() && !force {
        bail!(
            "{} already installed — use --force to replace, or `iotctl rule delete {}` first",
            dest.display(),
            rule.id
        );
    }
    fs::create_dir_all(rules_dir).with_context(|| format!("mkdir -p {}", rules_dir.display()))?;
    // The engine follows this directory, so the file has to appear whole. It
    // only looks at `*.yaml`.
    let part = dest.with_extension("part");
    fs::copy(src, &part)
        .and_then(|_| fs::rename(&part, &dest))
        .with_context(|| format!("copy {} → {}", src.display(), dest.display()))?;
    println!(
        "installed rule {} ({} triggers, {} actions) → {}",
        rule.id,
        rule.triggers.len(),
        rule.actions.len(),
        dest.display()
    );
    Ok(())
}

// ------------------------------------------------------------- list

fn list(rules_dir: &Path) -> Result<()> {
    if !rules_dir.exists() {
        println!("(no rules installed at {})", rules_dir.display());
        return Ok(());
    }
    let mut rules: Vec<Rule> = Vec::new();
    for entry in
        fs::read_dir(rules_dir).with_context(|| format!("read_dir {}", rules_dir.display()))?
    {
        let entry = entry?;
        if !entry.file_type()?.is_file() {
            continue;
        }
        let path = entry.path();
        if path.extension().and_then(|s| s.to_str()) != Some("yaml") {
            continue;
        }
        match Rule::from_file(&path) {
            Ok(r) => rules.push(r),
            Err(e) => tracing::warn!(
                path = %path.display(),
                error = %format!("{e:#}"),
                "skipping unreadable rule"
            ),
        }
    }
    if rules.is_empty() {
        println!("(no rules installed at {})", rules_dir.display());
        return Ok(());
    }
    rules.sort_by(|a, b| a.id.cmp(&b.id));
    println!("{:<36} {:<60} {:<8}", "ID", "DESCRIPTION", "ACTIONS");
    for r in &rules {
        let description = if r.description.is_empty() {
            "-"
        } else {
            r.description.as_str()
        };
        let description = truncate(description, 60);
        println!("{:<36} {:<60} {:<8}", r.id, description, r.actions.len());
        if !r.enabled {
            println!("    disabled");
        }
        // Continuation line so the main row stays grep-friendly.
        for t in &r.triggers {
            println!("    trigger: {t}");
        }
        for (name, subject) in &r.inputs {
            println!("    input {name}: {subject}");
        }
    }
    Ok(())
}

fn truncate(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_owned()
    } else {
        let cut: String = s.chars().take(max.saturating_sub(1)).collect();
        format!("{cut}…")
    }
}

// ------------------------------------------------------------- delete

fn delete(id: &str, rules_dir: &Path) -> Result<()> {
    let path = rules_dir.join(format!("{id}.yaml"));
    if !path.is_file() {
        bail!("{} is not installed under {}", id, rules_dir.display());
    }
    fs::remove_file(&path).with_context(|| format!("remove {}", path.display()))?;
    println!("deleted rule {id} ({})", path.display());
    Ok(())
}

// ------------------------------------------------------------- test

fn parse_time(arg: &str) -> Result<NaiveTime, String> {
    NaiveTime::parse_from_str(arg, "%H:%M").map_err(|e| e.to_string())
}

fn test(
    rule_path: &Path,
    subject_override: Option<&str>,
    payload: &str,
    inputs: &str,
    time: Option<NaiveTime>,
    sun_elevation: Option<f64>,
    house: HouseMode,
) -> Result<()> {
    let rule = Rule::from_file(rule_path)
        .with_context(|| format!("compile rule {}", rule_path.display()))?;
    let subject = subject_override
        .map(ToOwned::to_owned)
        .or_else(|| match rule.triggers.first()? {
            Trigger::Subject(subject) => Some(subject.clone()),
            other => other.input().map_or_else(
                || Some(other.to_string()),
                |name| rule.inputs.get(name).cloned(),
            ),
        })
        .ok_or_else(|| anyhow!("rule has no triggers and no --subject provided"))?;

    if subject_override.is_some() && !rule.triggers_on(&subject) {
        println!(
            "subject `{subject}` does NOT match any of the rule's triggers; \
             the rule would not fire"
        );
        return Ok(());
    }

    let payload_json = read_payload(payload)?;
    let now = Local::now();
    let now = match time {
        Some(time) => now
            .with_time(time)
            .earliest()
            .ok_or_else(|| anyhow!("the clocks skip {time} today"))?,
        None => now,
    };
    let vars = Vars {
        payload: payload_json.clone(),
        inputs: test_inputs(&rule, &subject, &payload_json, inputs)?,
        now: now.fixed_offset(),
        sun_elevation,
        house,
    };
    println!("rule    {}", rule.id);
    println!("subject {subject}");
    println!("payload {payload_json}");
    if !rule.inputs.is_empty() {
        println!("inputs  {}", serde_json::to_string(&vars.inputs)?);
    }
    println!("time    {}", vars.now.format("%a %H:%M"));

    match expr::eval_bool(&rule.when, &vars) {
        Ok(true) => {
            println!(
                "when    → true; rule would fire{}:",
                if rule.fire == Fire::BecomesTrue {
                    " (once, until it has been false)"
                } else {
                    ""
                }
            );
            for action in &rule.actions {
                match action {
                    RawAction::Publish {
                        subject: s,
                        iot_type,
                        payload: p,
                        payload_template,
                    } => {
                        let rendered = payload_template
                            .as_ref()
                            .map(|t| t.render(&subject, &payload_json));
                        println!(
                            "  publish → {s} (iot-type={iot_type}, payload={})",
                            rendered.as_ref().unwrap_or(p)
                        );
                    }
                    RawAction::Log { level, message } => {
                        let message = interpolate(message, &subject, &payload_json);
                        println!("  log     → {level}: {message}");
                    }
                    RawAction::Light(light) => {
                        println!("  light   → {} {}", light.subject, light.payload);
                    }
                    RawAction::Scene(id) => println!("  scene   → {id}"),
                    RawAction::House(mode) => println!("  house   → {}", mode.as_str()),
                    RawAction::Wait(span) => println!("  wait    → {} s", span.0.num_seconds()),
                    RawAction::Require(check) => println!("  require → {}", check.source),
                }
            }
        }
        Ok(false) => println!("when    → false; rule would NOT fire"),
        Err(e) => println!("when    → evaluation error: {e}"),
    }
    Ok(())
}

/// The rule's inputs as the engine would see them: `--inputs`, with the
/// message that woke the rule already in place.
fn test_inputs(
    rule: &Rule,
    subject: &str,
    payload: &serde_json::Value,
    inputs: &str,
) -> Result<serde_json::Map<String, serde_json::Value>> {
    let mut inputs: serde_json::Map<_, _> =
        serde_json::from_value(read_payload(inputs)?).context("--inputs must be a JSON object")?;
    for (name, input_subject) in &rule.inputs {
        if input_subject == subject && !inputs.contains_key(name) {
            inputs.insert(name.clone(), payload.clone());
        }
        if !inputs.contains_key(name) {
            println!("note    input `{name}` has no value; pass one with --inputs");
            inputs.insert(name.clone(), serde_json::json!({ "known": false }));
        }
        if let Some(input) = inputs.get_mut(name).and_then(|v| v.as_object_mut()) {
            input.entry("known").or_insert_with(|| true.into());
            input.entry("age_s").or_insert_with(|| 0.into());
        }
    }
    Ok(inputs)
}

// ------------------------------------------------------------- trace

async fn trace(id: &str, db: &Path, limit: u16) -> Result<()> {
    if !db.is_file() {
        bail!(
            "{} does not exist; pass the engine's automation_db with --db",
            db.display()
        );
    }
    let read = async {
        Store::open_read_only(db)
            .await?
            .traces(id, limit.into())
            .await
    };
    let traces = read
        .await
        .with_context(|| format!("read {}", db.display()))?;
    if traces.is_empty() {
        println!("(nothing recorded for rule {id})");
    }
    for t in traces {
        let at = t.last_at.with_timezone(&Local).format("%Y-%m-%d %H:%M:%S");
        print!("{at}  {:<9} {}", t.outcome, t.trigger);
        if t.times > 1 {
            print!(" (x{})", t.times);
        }
        println!();
        if !t.reason.is_empty() {
            println!("    {}", t.reason);
        }
        println!("    {}", t.detail);
    }
    Ok(())
}

/// `payload` is either raw JSON (`'{"foo":1}'`) or `@path/to/file.json`.
fn read_payload(arg: &str) -> Result<serde_json::Value> {
    let raw = if let Some(path) = arg.strip_prefix('@') {
        fs::read_to_string(path).with_context(|| format!("read {path}"))?
    } else {
        arg.to_owned()
    };
    serde_json::from_str(&raw).with_context(|| "parse payload as JSON")
}

#[cfg(test)]
#[allow(clippy::expect_used, clippy::unwrap_used)]
mod tests {
    use super::*;

    const DEMO_RULE: &str = r#"
id: kitchen-fan-hot
description: Turn kitchen fan on when temp > 25 C.
triggers:
  - device.zigbee2mqtt.kitchen-temp.temperature.state
when: "payload.value > 25"
actions:
  - !publish
    subject: cmd.zigbee2mqtt.kitchen-fan.switch
    iot_type: iot.device.v1.Command
"#;

    fn write_rule(dir: &Path, body: &str) -> PathBuf {
        let src = dir.join("r.yaml");
        fs::write(&src, body).unwrap();
        src
    }

    #[test]
    fn add_rejects_collision_without_force() {
        let src_dir = tempfile::tempdir().unwrap();
        let rules_dir = tempfile::tempdir().unwrap();
        let src = write_rule(src_dir.path(), DEMO_RULE);

        add(&src, rules_dir.path(), false).unwrap();
        let err = add(&src, rules_dir.path(), false).unwrap_err();
        assert!(format!("{err:#}").contains("already installed"));
        // With force it succeeds.
        add(&src, rules_dir.path(), true).unwrap();
    }

    #[test]
    fn list_picks_up_installed_rule() {
        let src_dir = tempfile::tempdir().unwrap();
        let rules_dir = tempfile::tempdir().unwrap();
        let src = write_rule(src_dir.path(), DEMO_RULE);
        add(&src, rules_dir.path(), false).unwrap();

        // list() prints to stdout — just confirm it returns Ok and
        // the file landed where expected.
        list(rules_dir.path()).unwrap();
        assert!(rules_dir.path().join("kitchen-fan-hot.yaml").is_file());
    }

    #[test]
    fn delete_removes_rule() {
        let src_dir = tempfile::tempdir().unwrap();
        let rules_dir = tempfile::tempdir().unwrap();
        let src = write_rule(src_dir.path(), DEMO_RULE);
        add(&src, rules_dir.path(), false).unwrap();
        delete("kitchen-fan-hot", rules_dir.path()).unwrap();
        assert!(!rules_dir.path().join("kitchen-fan-hot.yaml").exists());

        // Second delete should fail with a clear message.
        let err = delete("kitchen-fan-hot", rules_dir.path()).unwrap_err();
        assert!(format!("{err:#}").contains("not installed"));
    }

    #[tokio::test]
    async fn trace_reads_the_engines_database() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("automation.db");
        assert!(trace("r", &db, 5).await.is_err(), "no database");
        let store = Store::open(&db).await.unwrap();
        let entry = iot_automation::store::Trace {
            first_at: chrono::Utc::now(),
            last_at: chrono::Utc::now(),
            times: 2,
            trigger: "at 22:30".into(),
            outcome: "skipped".into(),
            reason: "the condition is false".into(),
            detail: serde_json::json!({}),
        };
        store.add_trace("r", &entry).await.unwrap();
        // While the engine has it open.
        trace("r", &db, 5).await.unwrap();
    }

    #[test]
    fn read_payload_accepts_inline_and_file() {
        let inline = read_payload(r#"{"value":25}"#).unwrap();
        assert_eq!(inline["value"], 25);

        let tmp = tempfile::NamedTempFile::new().unwrap();
        fs::write(tmp.path(), r#"{"value":99}"#).unwrap();
        let from_file = read_payload(&format!("@{}", tmp.path().display())).unwrap();
        assert_eq!(from_file["value"], 99);
    }
}
