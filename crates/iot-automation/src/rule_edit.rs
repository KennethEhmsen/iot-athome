//! What the panel can do with rules: read, write and try them.
//!
//! The files are the truth. People edit them with other tools too, so a save
//! names the version it started from, and never replaces another one.

use anyhow::{Context as _, Result};
use chrono::{DateTime, Local, Utc};
use iot_bus::Bus;
use iot_proto_core::iot::automation::v1::{Rule as RuleProto, SaveRuleResponse, TryRuleResponse};
use serde_json::json;
use tonic::Status;

use crate::api::{RuleTask, SaveRule, Source};
use crate::core::Core;
use crate::dir::{valid_id, Entry};
use crate::engine::{failed, reload_rules};
use crate::rule::{Rule, RuleDir};
use crate::rule_file;
use crate::store::Trace;

/// How many traces the panel gets.
const TRACES_SHOWN: i64 = 50;

pub async fn do_task(
    task: RuleTask,
    dir: &mut RuleDir,
    core: &mut Core<Bus, Local>,
    now: DateTime<Utc>,
) {
    // Whoever asked may have hung up; then nobody needs the answer.
    match task {
        RuleTask::List(reply) => {
            let _ = reply.send(list_rules(dir, core).await.map_err(failed));
        }
        RuleTask::Save(save, reply) => {
            let _ = reply.send(save_rule(*save, dir, core, now).await);
        }
        RuleTask::Enable {
            id,
            enabled,
            by,
            reply,
        } => {
            let result = async {
                let yaml = rule_source(dir, &id)?;
                let yaml = rule_file::set_enabled(&yaml, enabled).ok_or_else(|| {
                    Status::failed_precondition("change `enabled` in the rule's YAML")
                })?;
                write_rule(&id, &yaml, &by, dir, core, now).await
            };
            let _ = reply.send(result.await);
        }
        RuleTask::Delete(id, by, reply) => {
            let result = async {
                let Some(yaml) = dir.source(&id).context("read the rule")? else {
                    return Ok(false);
                };
                let deleted = dir.remove(&id).context("remove the rule")?;
                reload_rules(dir, core, now).await?;
                let entry = json!({ "rule_id": id, "by": by, "yaml": yaml });
                core.audit_entry("automation.rule_deleted", entry).await;
                Ok(deleted)
            };
            let _ = reply.send(result.await.map_err(failed));
        }
        RuleTask::Try(source, reply) => {
            let _ = reply.send(try_rule(source, core, now).await);
        }
        RuleTask::Traces(id, reply) => {
            let traces = core.traces_of(&id, TRACES_SHOWN).await;
            let _ = reply.send(traces.map_err(failed));
        }
    }
}

async fn list_rules(dir: &RuleDir, core: &Core<Bus, Local>) -> Result<Vec<RuleProto>> {
    let mut last = core.last_runs().await?;
    dir.entries()
        .into_iter()
        .map(|entry| {
            // Gone since the last poll: the next one sees it.
            let yaml = dir.source(&entry.id)?.unwrap_or_default();
            let last = last.remove(&entry.id);
            Ok(rule_to_proto(entry, yaml, last.as_ref(), core))
        })
        .collect()
}

fn rule_to_proto(
    entry: Entry<Rule>,
    yaml: String,
    last: Option<&Trace>,
    core: &Core<Bus, Local>,
) -> RuleProto {
    let Entry { id, item, error } = entry;
    let problems = item.map(|rule| core.problems(&rule));
    let status = json!({ "last": last, "problems": problems.unwrap_or_default() });
    RuleProto {
        id,
        config_json: rule_file::to_json(&yaml).map_or_else(String::new, |c| c.to_string()),
        version: rule_file::version(&yaml),
        yaml,
        error: error.unwrap_or_default(),
        status_json: status.to_string(),
    }
}

/// The text of the rule `id`.
fn rule_source(dir: &RuleDir, id: &str) -> Result<String, Status> {
    dir.source(id)
        .map_err(|e| failed(e.into()))?
        .ok_or_else(|| Status::not_found(format!("there is no rule `{id}`")))
}

/// Check and write a rule, and use it from now on.
async fn write_rule(
    id: &str,
    yaml: &str,
    by: &str,
    dir: &mut RuleDir,
    core: &mut Core<Bus, Local>,
    now: DateTime<Utc>,
) -> Result<RuleProto, Status> {
    let rule = Rule::from_yaml(yaml).map_err(|e| Status::invalid_argument(e.to_string()))?;
    if rule.id != id {
        return Err(Status::invalid_argument(format!(
            "a rule keeps its id: `{id}`"
        )));
    }
    let result = async {
        dir.write(id, yaml).context("write the rule")?;
        reload_rules(dir, core, now).await?;
        let entry = json!({ "rule_id": id, "by": by, "yaml": yaml });
        core.audit_entry("automation.rule_saved", entry).await;
        let entry = Entry {
            id: id.to_owned(),
            item: Some(rule),
            error: None,
        };
        let last = core.last_runs().await?.remove(id);
        Ok(rule_to_proto(entry, yaml.to_owned(), last.as_ref(), core))
    };
    result.await.map_err(failed)
}

async fn save_rule(
    save: SaveRule,
    dir: &mut RuleDir,
    core: &mut Core<Bus, Local>,
    now: DateTime<Utc>,
) -> Result<SaveRuleResponse, Status> {
    let SaveRule {
        id,
        mut source,
        version,
        by,
    } = save;
    // The files may have changed within the last second.
    reload_rules(dir, core, now).await.map_err(failed)?;
    let taken: Vec<_> = dir.entries().into_iter().map(|e| e.id).collect();
    let id = if let Some(id) = id {
        if rule_file::version(&rule_source(dir, &id)?) != version {
            return Err(Status::aborted(
                "someone else has changed this rule since you opened it",
            ));
        }
        if let Source::Form(form) = &mut source {
            form["id"] = id.clone().into();
        }
        id
    } else {
        match &mut source {
            Source::Form(form) if form["id"].as_str().unwrap_or_default().is_empty() => {
                let base = iot_core::slug(form["name"].as_str().unwrap_or_default(), "rule");
                let id = (1..100)
                    .map(|n| match n {
                        1 => base.clone(),
                        n => format!("{base}-{n}"),
                    })
                    .find(|id| !taken.contains(id))
                    .ok_or_else(|| Status::invalid_argument("too many rules with that name"))?;
                form["id"] = id.clone().into();
                id
            }
            _ => {
                let id = compile(&source)?.1.id;
                if taken.contains(&id) {
                    return Err(Status::already_exists(format!(
                        "there already is a rule `{id}`"
                    )));
                }
                // It names a file.
                if !valid_id(&id) {
                    return Err(Status::invalid_argument(format!(
                        "`{id}` is not a rule id: use a-z, 0-9 and -"
                    )));
                }
                id
            }
        }
    };
    let (yaml, rule) = compile(&source)?;
    let saved = write_rule(&id, &yaml, &by, dir, core, now).await?;
    Ok(SaveRuleResponse {
        rule: Some(saved),
        notes: core.overlaps(&rule),
    })
}

/// The rule's text, and the rule.
fn compile(source: &Source) -> Result<(String, Rule), Status> {
    let yaml = match source {
        Source::Yaml(yaml) => yaml.clone(),
        Source::Form(form) => rule_file::from_json(form).map_err(Status::invalid_argument)?,
    };
    let rule = Rule::from_yaml(&yaml).map_err(|e| Status::invalid_argument(e.to_string()))?;
    Ok((yaml, rule))
}

async fn try_rule(
    mut source: Source,
    core: &Core<Bus, Local>,
    now: DateTime<Utc>,
) -> Result<TryRuleResponse, Status> {
    if let Source::Form(form) = &mut source {
        // Nobody has to name a rule to try it.
        if form["id"].as_str().unwrap_or_default().is_empty() {
            form["id"] = "new-rule".into();
        }
    }
    let (yaml, rule) = compile(&source)?;
    let mut notes = core.problems(&rule);
    notes.extend(core.overlaps(&rule));
    Ok(TryRuleResponse {
        config_json: rule_file::to_json(&yaml).map_or_else(String::new, |c| c.to_string()),
        yaml,
        result_json: core.try_rule(&rule, now).await.to_string(),
        notes,
    })
}
