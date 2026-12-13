-- Cache of what the attendance system reports. No credentials, cookies or tokens here, ever.
CREATE TABLE punches (
    date   TEXT    NOT NULL,          -- ISO YYYY-MM-DD
    at     INTEGER NOT NULL,          -- minutes since midnight
    kind   TEXT    NOT NULL,          -- In | Out
    status TEXT    NOT NULL,          -- Approved | Pending | Rejected
    source TEXT    NOT NULL,          -- Device | Manual
    PRIMARY KEY (date, at, kind)
);

CREATE TABLE leaves (
    id     TEXT    PRIMARY KEY,
    date   TEXT    NOT NULL,
    kind   TEXT    NOT NULL,          -- Hourly | Daily
    start  INTEGER,                   -- minutes, hourly only
    end    INTEGER,
    status TEXT    NOT NULL
);

CREATE INDEX leaves_date ON leaves (date);

CREATE TABLE sync_state (
    key   TEXT PRIMARY KEY,
    value TEXT NOT NULL
);
