-- iot-automation: what the engine must remember across a restart.
-- ADR-0007: forward-only; never edit this file after the first release that shipped it.
-- Times are Unix milliseconds, UTC.

-- The rule text the rows below belong to. A changed rule starts afresh.
CREATE TABLE rules (
    rule_id     TEXT NOT NULL PRIMARY KEY,
    hash        TEXT NOT NULL
);

-- `for:` triggers whose value has held since `due_at` minus the duration.
-- NULL: already fired for this stretch.
CREATE TABLE holds (
    rule_id     TEXT NOT NULL,
    trigger_ix  INTEGER NOT NULL,
    due_at      INTEGER,
    PRIMARY KEY (rule_id, trigger_ix)
);

-- Runs paused at a `!wait`. NULL `due_at`: queued behind another run.
CREATE TABLE runs (
    id          INTEGER PRIMARY KEY AUTOINCREMENT,
    rule_id     TEXT NOT NULL,
    step        INTEGER NOT NULL,
    due_at      INTEGER,
    trigger_by  TEXT NOT NULL,
    payload     TEXT NOT NULL
);

-- `becomes_true` rules that have fired and not been false since.
CREATE TABLE fired (
    rule_id     TEXT NOT NULL PRIMARY KEY
);

-- One row: when the engine last looked at the clock.
CREATE TABLE clock (
    id          INTEGER NOT NULL PRIMARY KEY CHECK (id = 1),
    last_tick   INTEGER NOT NULL
);

CREATE TABLE traces (
    id          INTEGER PRIMARY KEY AUTOINCREMENT,
    rule_id     TEXT NOT NULL,
    first_at    INTEGER NOT NULL,
    last_at     INTEGER NOT NULL,
    -- Identical "did not run" results in a row share one trace.
    times       INTEGER NOT NULL DEFAULT 1,
    trigger_by  TEXT NOT NULL,
    outcome     TEXT NOT NULL,
    reason      TEXT NOT NULL,
    detail      TEXT NOT NULL
);

CREATE INDEX idx_traces_rule ON traces(rule_id, id);
