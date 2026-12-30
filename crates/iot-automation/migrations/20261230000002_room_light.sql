-- Where each room light is in its cycle, as JSON.
CREATE TABLE room_states (
    room        TEXT NOT NULL PRIMARY KEY,
    state       TEXT NOT NULL
);
