-- Rooms with a name and an icon. `device_rooms.room` holds their ids.
CREATE TABLE rooms (
    id          TEXT NOT NULL PRIMARY KEY,     -- slug of the first name
    name        TEXT NOT NULL,
    icon        TEXT NOT NULL DEFAULT ''
);
