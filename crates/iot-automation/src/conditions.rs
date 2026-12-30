//! What decides whether a rule fires, beyond the message that woke it: the
//! last value of its `inputs`, the time of day, and for `becomes_true` rules whether
//! the condition was already true.

use std::collections::{HashMap, HashSet};
use std::sync::{Mutex, MutexGuard, PoisonError};

use serde_json::Value;

use crate::expr::{eval_bool_with_timeout, ExprError, LocalTime, Vars};
use crate::rule::{Fire, Rule};

/// Memory shared by all rules. Empty at startup: a rule with inputs waits
/// until each of them has reported, and a `becomes_true` rule whose condition is true
/// the first time it's checked fires.
#[derive(Debug)]
pub struct Conditions {
    clock: fn() -> LocalTime,
    /// Last decoded payload per input subject.
    inputs: Mutex<HashMap<String, Value>>,
    /// Ids of `becomes_true` rules that have fired and not been false since.
    fired: Mutex<HashSet<String>>,
}

impl Conditions {
    #[must_use]
    pub fn new(clock: fn() -> LocalTime) -> Self {
        Self {
            clock,
            inputs: Mutex::default(),
            fired: Mutex::default(),
        }
    }

    /// Remember `payload` if any rule uses `subject` as an input.
    pub fn observe(&self, rules: &[Rule], subject: &str, payload: &Value) {
        if rules
            .iter()
            .any(|r| r.inputs.values().any(|s| s == subject))
        {
            lock(&self.inputs).insert(subject.to_owned(), payload.clone());
        }
    }

    /// Should `rule` fire now? Call [`Self::mark_fired`] once its actions
    /// went out; until then a `becomes_true` rule is still due.
    ///
    /// # Errors
    /// The `when` expression failed or timed out.
    pub async fn is_due(&self, rule: &Rule, payload: &Value) -> Result<bool, ExprError> {
        let Some(inputs) = self.inputs_of(rule) else {
            return Ok(false);
        };
        let vars = Vars {
            payload: payload.clone(),
            inputs,
            now: (self.clock)(),
        };
        let holds = eval_bool_with_timeout(&rule.when, vars).await?;
        if rule.fire == Fire::EveryMessage {
            return Ok(holds);
        }
        let mut fired = lock(&self.fired);
        if !holds {
            fired.remove(&rule.id);
        }
        Ok(holds && !fired.contains(&rule.id))
    }

    pub fn mark_fired(&self, rule: &Rule) {
        if rule.fire == Fire::BecomesTrue {
            lock(&self.fired).insert(rule.id.clone());
        }
    }

    /// The rule's inputs by name; `None` while one hasn't reported yet.
    fn inputs_of(&self, rule: &Rule) -> Option<serde_json::Map<String, Value>> {
        let seen = lock(&self.inputs);
        rule.inputs
            .iter()
            .map(|(name, subject)| Some((name.clone(), seen.get(subject)?.clone())))
            .collect()
    }
}

/// Every update is a single insert or remove, so a panic elsewhere can't
/// leave these half-written.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
#[allow(clippy::expect_used, clippy::unwrap_used)]
mod tests {
    use super::*;
    use serde_json::json;

    const CLOUDS: &str = "device.weather.home.cloud_cover.state";
    const DAYLIGHT: &str = "device.weather.home.daylight.state";

    fn example(name: &str) -> Rule {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/rules");
        Rule::from_file(&dir.join(name)).unwrap()
    }

    fn at(hour: u32) -> LocalTime {
        LocalTime { hour, minute: 0 }
    }

    fn observe(c: &Conditions, rule: &Rule, subject: &str, value: &Value) -> Value {
        let payload = json!({ "value": value });
        c.observe(std::slice::from_ref(rule), subject, &payload);
        payload
    }

    /// Report the cloud cover, which wakes both rules. Does this one fire?
    async fn clouds(c: &Conditions, rule: &Rule, percent: f64) -> bool {
        assert!(rule.triggers_on(CLOUDS) && !rule.triggers_on(DAYLIGHT));
        let payload = observe(c, rule, CLOUDS, &json!(percent));
        let due = c.is_due(rule, &payload).await.unwrap();
        if due {
            c.mark_fired(rule);
        }
        due
    }

    #[tokio::test]
    async fn overcast_lamp_turns_on_once_per_overcast_spell() {
        let rule = example("overcast-lamp-on.yaml");
        let c = Conditions::new(|| at(12));
        assert!(!clouds(&c, &rule, 100.0).await, "daylight not known yet");
        observe(&c, &rule, DAYLIGHT, &json!(true));
        assert!(clouds(&c, &rule, 100.0).await);
        assert!(!clouds(&c, &rule, 97.0).await, "still overcast");
        assert!(!clouds(&c, &rule, 40.0).await);
        assert!(clouds(&c, &rule, 95.0).await, "overcast again");
    }

    #[tokio::test]
    async fn overcast_lamp_does_not_turn_on_in_the_dark_or_early() {
        let rule = example("overcast-lamp-on.yaml");
        let noon = Conditions::new(|| at(12));
        observe(&noon, &rule, DAYLIGHT, &json!(false));
        assert!(!clouds(&noon, &rule, 100.0).await);

        let early = Conditions::new(|| at(5));
        observe(&early, &rule, DAYLIGHT, &json!(true));
        assert!(!clouds(&early, &rule, 100.0).await);
    }

    #[tokio::test]
    async fn overcast_lamp_turns_off_when_it_clears_or_at_bedtime() {
        let rule = example("overcast-lamp-off.yaml");
        let evening = Conditions::new(|| at(18));
        observe(&evening, &rule, DAYLIGHT, &json!(false));
        assert!(
            !clouds(&evening, &rule, 10.0).await,
            "a clear sky after sunset is no reason to turn it off"
        );
        observe(&evening, &rule, DAYLIGHT, &json!(true));
        assert!(!clouds(&evening, &rule, 80.0).await);
        assert!(clouds(&evening, &rule, 10.0).await);

        let bedtime = Conditions::new(|| at(23));
        observe(&bedtime, &rule, DAYLIGHT, &json!(false));
        assert!(clouds(&bedtime, &rule, 100.0).await);
        assert!(!clouds(&bedtime, &rule, 100.0).await);
    }

    #[tokio::test]
    async fn a_becomes_true_rule_stays_due_until_marked_fired() {
        let rule = example("overcast-lamp-on.yaml");
        let c = Conditions::new(|| at(12));
        observe(&c, &rule, DAYLIGHT, &json!(true));
        let payload = observe(&c, &rule, CLOUDS, &json!(100));
        assert!(c.is_due(&rule, &payload).await.unwrap());
        assert!(
            c.is_due(&rule, &payload).await.unwrap(),
            "the action failed"
        );
        c.mark_fired(&rule);
        assert!(!c.is_due(&rule, &payload).await.unwrap());
    }
}
