//! What the engine must remember across a restart, in SQLite.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;

use chrono::{DateTime, Utc};
use serde::Serialize;
use serde_json::Value;
use sqlx::sqlite::{
    SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions, SqliteRow, SqliteSynchronous,
};
use sqlx::{Row as _, SqlitePool};

pub type Result<T> = std::result::Result<T, sqlx::Error>;

/// Traces kept per rule.
pub const TRACES_PER_RULE: i64 = 50;

/// A run that waits, for a time or for its turn.
#[derive(Debug, Clone, PartialEq)]
pub struct Run {
    /// 0 until stored.
    pub id: i64,
    pub rule_id: String,
    /// Index of the next action.
    pub step: usize,
    /// `None`: queued behind another run of the same rule.
    pub due_at: Option<DateTime<Utc>>,
    pub trigger: String,
    pub payload: Value,
}

/// `(rule id, trigger index)` → when it fires, or `None` if it already has.
pub type Holds = BTreeMap<(String, usize), Option<DateTime<Utc>>>;

/// How one attempt to run a rule went, and why.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Trace {
    pub first_at: DateTime<Utc>,
    pub last_at: DateTime<Utc>,
    pub times: i64,
    pub trigger: String,
    /// `ran`, `waiting`, `skipped`, `stopped`, `cancelled` or `failed`.
    pub outcome: String,
    pub reason: String,
    /// What the condition saw and what was sent.
    pub detail: Value,
}

#[derive(Debug, Clone)]
pub struct Store {
    pool: SqlitePool,
}

fn millis(t: DateTime<Utc>) -> i64 {
    t.timestamp_millis()
}

fn time(ms: i64) -> DateTime<Utc> {
    DateTime::from_timestamp_millis(ms).unwrap_or_default()
}

fn index(n: i64) -> usize {
    usize::try_from(n).unwrap_or_default()
}

fn sql_index(n: usize) -> i64 {
    i64::try_from(n).unwrap_or(i64::MAX)
}

impl Store {
    /// Open the database at `path`, creating it if needed.
    ///
    /// # Errors
    /// The file can't be opened or migrated.
    pub async fn open(path: &Path) -> Result<Self> {
        let options = SqliteConnectOptions::new()
            .filename(path)
            .create_if_missing(true)
            .journal_mode(SqliteJournalMode::Wal)
            .synchronous(SqliteSynchronous::Normal);
        Self::connect(options).await
    }

    /// Open an existing database without changing it.
    ///
    /// # Errors
    /// The file doesn't exist or isn't readable.
    pub async fn open_read_only(path: &Path) -> Result<Self> {
        let options = SqliteConnectOptions::new().filename(path).read_only(true);
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(options)
            .await?;
        Ok(Self { pool })
    }

    /// A database that is gone when dropped.
    ///
    /// # Errors
    /// SQLite couldn't start.
    pub async fn in_memory() -> Result<Self> {
        Self::connect(SqliteConnectOptions::new().in_memory(true)).await
    }

    async fn connect(options: SqliteConnectOptions) -> Result<Self> {
        // One connection: the engine is a single task, and every connection
        // to an in-memory database would be a new, empty one.
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .idle_timeout(None)
            .max_lifetime(None)
            .connect_with(options)
            .await?;
        sqlx::migrate!("./migrations").run(&pool).await?;
        Ok(Self { pool })
    }

    // ------------------------------------------------------------ rules

    pub async fn rule_hashes(&self) -> Result<HashMap<String, String>> {
        sqlx::query_as("SELECT rule_id, hash FROM rules")
            .fetch_all(&self.pool)
            .await
            .map(|rows: Vec<(String, String)>| rows.into_iter().collect())
    }

    /// Forget timers and runs of a rule that is new, changed or (`hash` is
    /// `None`) gone. Traces stay.
    pub async fn reset_rule(&self, rule_id: &str, hash: Option<&str>) -> Result<()> {
        let mut tx = self.pool.begin().await?;
        for sql in [
            "DELETE FROM holds WHERE rule_id = ?",
            "DELETE FROM runs WHERE rule_id = ?",
            "DELETE FROM fired WHERE rule_id = ?",
            "DELETE FROM rules WHERE rule_id = ?",
        ] {
            sqlx::query(sql).bind(rule_id).execute(&mut *tx).await?;
        }
        if let Some(hash) = hash {
            sqlx::query("INSERT INTO rules (rule_id, hash) VALUES (?, ?)")
                .bind(rule_id)
                .bind(hash)
                .execute(&mut *tx)
                .await?;
        }
        tx.commit().await
    }

    // ------------------------------------------------------------ holds

    pub async fn holds(&self) -> Result<Holds> {
        let rows: Vec<(String, i64, Option<i64>)> =
            sqlx::query_as("SELECT rule_id, trigger_ix, due_at FROM holds")
                .fetch_all(&self.pool)
                .await?;
        Ok(rows
            .into_iter()
            .map(|(rule, ix, due)| ((rule, index(ix)), due.map(time)))
            .collect())
    }

    pub async fn set_hold(
        &self,
        (rule_id, ix): &(String, usize),
        due: Option<DateTime<Utc>>,
    ) -> Result<()> {
        sqlx::query("INSERT OR REPLACE INTO holds (rule_id, trigger_ix, due_at) VALUES (?, ?, ?)")
            .bind(rule_id)
            .bind(sql_index(*ix))
            .bind(due.map(millis))
            .execute(&self.pool)
            .await
            .map(drop)
    }

    pub async fn clear_hold(&self, (rule_id, ix): &(String, usize)) -> Result<()> {
        sqlx::query("DELETE FROM holds WHERE rule_id = ? AND trigger_ix = ?")
            .bind(rule_id)
            .bind(sql_index(*ix))
            .execute(&self.pool)
            .await
            .map(drop)
    }

    // ------------------------------------------------------------- runs

    pub async fn runs(&self) -> Result<Vec<Run>> {
        let rows = sqlx::query(
            "SELECT id, rule_id, step, due_at, trigger_by, payload FROM runs ORDER BY id",
        )
        .fetch_all(&self.pool)
        .await?;
        rows.iter()
            .map(|r| {
                Ok(Run {
                    id: r.try_get("id")?,
                    rule_id: r.try_get("rule_id")?,
                    step: index(r.try_get("step")?),
                    due_at: r.try_get::<Option<i64>, _>("due_at")?.map(time),
                    trigger: r.try_get("trigger_by")?,
                    payload: json(r.try_get("payload")?),
                })
            })
            .collect()
    }

    /// Insert or update `run`. Returns its id.
    pub async fn save_run(&self, run: &Run) -> Result<i64> {
        let id = (run.id != 0).then_some(run.id);
        sqlx::query_scalar(
            "INSERT INTO runs (id, rule_id, step, due_at, trigger_by, payload)
             VALUES (?, ?, ?, ?, ?, ?)
             ON CONFLICT (id) DO UPDATE SET step = excluded.step, due_at = excluded.due_at
             RETURNING id",
        )
        .bind(id)
        .bind(&run.rule_id)
        .bind(sql_index(run.step))
        .bind(run.due_at.map(millis))
        .bind(&run.trigger)
        .bind(run.payload.to_string())
        .fetch_one(&self.pool)
        .await
    }

    pub async fn delete_run(&self, id: i64) -> Result<()> {
        sqlx::query("DELETE FROM runs WHERE id = ?")
            .bind(id)
            .execute(&self.pool)
            .await
            .map(drop)
    }

    // ------------------------------------------------------ becomes_true

    pub async fn fired(&self) -> Result<HashSet<String>> {
        sqlx::query_scalar("SELECT rule_id FROM fired")
            .fetch_all(&self.pool)
            .await
            .map(|ids: Vec<String>| ids.into_iter().collect())
    }

    pub async fn set_fired(&self, rule_id: &str, fired: bool) -> Result<()> {
        let sql = if fired {
            "INSERT OR IGNORE INTO fired (rule_id) VALUES (?)"
        } else {
            "DELETE FROM fired WHERE rule_id = ?"
        };
        sqlx::query(sql)
            .bind(rule_id)
            .execute(&self.pool)
            .await
            .map(drop)
    }

    // ------------------------------------------------------- room light

    pub async fn room_state<T: serde::de::DeserializeOwned>(
        &self,
        room: &str,
    ) -> Result<Option<T>> {
        let json: Option<String> =
            sqlx::query_scalar("SELECT state FROM room_states WHERE room = ?")
                .bind(room)
                .fetch_optional(&self.pool)
                .await?;
        // One from an older version may not fit. Then the room starts over.
        Ok(json.and_then(|j| serde_json::from_str(&j).ok()))
    }

    pub async fn set_room_state(&self, room: &str, state: &Value) -> Result<()> {
        sqlx::query("INSERT OR REPLACE INTO room_states (room, state) VALUES (?, ?)")
            .bind(room)
            .bind(state.to_string())
            .execute(&self.pool)
            .await
            .map(drop)
    }

    pub async fn delete_room_state(&self, room: &str) -> Result<()> {
        sqlx::query("DELETE FROM room_states WHERE room = ?")
            .bind(room)
            .execute(&self.pool)
            .await
            .map(drop)
    }

    // ----------------------------------------------------- single values

    pub async fn recall<T: serde::de::DeserializeOwned>(&self, name: &str) -> Result<Option<T>> {
        let json: Option<String> = sqlx::query_scalar("SELECT value FROM memory WHERE name = ?")
            .bind(name)
            .fetch_optional(&self.pool)
            .await?;
        Ok(json.and_then(|j| serde_json::from_str(&j).ok()))
    }

    pub async fn remember(&self, name: &str, value: &Value) -> Result<()> {
        sqlx::query("INSERT OR REPLACE INTO memory (name, value) VALUES (?, ?)")
            .bind(name)
            .bind(value.to_string())
            .execute(&self.pool)
            .await
            .map(drop)
    }

    // ------------------------------------------------------------ clock

    pub async fn last_tick(&self) -> Result<Option<DateTime<Utc>>> {
        sqlx::query_scalar("SELECT last_tick FROM clock WHERE id = 1")
            .fetch_optional(&self.pool)
            .await
            .map(|ms: Option<i64>| ms.map(time))
    }

    pub async fn set_last_tick(&self, now: DateTime<Utc>) -> Result<()> {
        sqlx::query("INSERT OR REPLACE INTO clock (id, last_tick) VALUES (1, ?)")
            .bind(millis(now))
            .execute(&self.pool)
            .await
            .map(drop)
    }

    // ----------------------------------------------------------- traces

    /// Store a trace and drop the rule's oldest beyond [`TRACES_PER_RULE`].
    /// Returns its id.
    pub async fn add_trace(&self, rule_id: &str, trace: &Trace) -> Result<i64> {
        let mut tx = self.pool.begin().await?;
        let id: i64 = sqlx::query_scalar(
            "INSERT INTO traces
                 (rule_id, first_at, last_at, times, trigger_by, outcome, reason, detail)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?) RETURNING id",
        )
        .bind(rule_id)
        .bind(millis(trace.first_at))
        .bind(millis(trace.last_at))
        .bind(trace.times)
        .bind(&trace.trigger)
        .bind(&trace.outcome)
        .bind(&trace.reason)
        .bind(trace.detail.to_string())
        .fetch_one(&mut *tx)
        .await?;
        sqlx::query(
            "DELETE FROM traces WHERE rule_id = ?1 AND id <=
                 (SELECT id FROM traces WHERE rule_id = ?1 ORDER BY id DESC LIMIT 1 OFFSET ?2)",
        )
        .bind(rule_id)
        .bind(TRACES_PER_RULE)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(id)
    }

    /// The same thing happened again.
    pub async fn repeat_trace(&self, id: i64, at: DateTime<Utc>, detail: &Value) -> Result<()> {
        sqlx::query("UPDATE traces SET times = times + 1, last_at = ?, detail = ? WHERE id = ?")
            .bind(millis(at))
            .bind(detail.to_string())
            .bind(id)
            .execute(&self.pool)
            .await
            .map(drop)
    }

    /// The rule's traces, newest first.
    pub async fn traces(&self, rule_id: &str, limit: i64) -> Result<Vec<Trace>> {
        let rows = sqlx::query(
            "SELECT first_at, last_at, times, trigger_by, outcome, reason, detail
             FROM traces WHERE rule_id = ? ORDER BY id DESC LIMIT ?",
        )
        .bind(rule_id)
        .bind(limit)
        .fetch_all(&self.pool)
        .await?;
        rows.iter().map(trace).collect()
    }

    /// Each rule's latest trace that isn't just "nothing to do".
    pub async fn last_runs(&self) -> Result<HashMap<String, Trace>> {
        let rows = sqlx::query(
            "SELECT rule_id, first_at, last_at, times, trigger_by, outcome, reason, detail
             FROM traces WHERE id IN
                 (SELECT MAX(id) FROM traces WHERE outcome <> 'skipped' GROUP BY rule_id)",
        )
        .fetch_all(&self.pool)
        .await?;
        rows.iter()
            .map(|r| Ok((r.try_get("rule_id")?, trace(r)?)))
            .collect()
    }
}

fn trace(row: &SqliteRow) -> Result<Trace> {
    Ok(Trace {
        first_at: time(row.try_get("first_at")?),
        last_at: time(row.try_get("last_at")?),
        times: row.try_get("times")?,
        trigger: row.try_get("trigger_by")?,
        outcome: row.try_get("outcome")?,
        reason: row.try_get("reason")?,
        detail: json(row.try_get("detail")?),
    })
}

fn json(text: &str) -> Value {
    serde_json::from_str(text).unwrap_or_default()
}
