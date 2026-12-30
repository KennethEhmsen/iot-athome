-- Single values the engine remembers, as JSON.
--   house: the house mode
--   undo:  how the lamps looked before the last scene
CREATE TABLE memory (
    name        TEXT NOT NULL PRIMARY KEY,
    value       TEXT NOT NULL
);
