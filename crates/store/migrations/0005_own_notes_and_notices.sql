-- What the user keeps in Shenavar about their days, and the notifications it gave. All of it stays
-- on this machine: never sent, logged or put in a problem report. Cleared on sign-out with the rest.

-- A free-text note on any day, future ones too. Not the hours' note (`noted_punches`), which counts.
CREATE TABLE day_notes (
    date TEXT PRIMARY KEY,            -- ISO YYYY-MM-DD
    text TEXT NOT NULL
);

-- Days the user left out of the balance («در تراز محاسبه نشود»).
CREATE TABLE skipped_days (
    date TEXT PRIMARY KEY             -- ISO YYYY-MM-DD
);

-- The notifications' list (the bell on Today). `day` and `minute` are when it was given.
CREATE TABLE notices (
    id     INTEGER PRIMARY KEY AUTOINCREMENT,
    day    TEXT    NOT NULL,          -- ISO YYYY-MM-DD
    minute INTEGER NOT NULL,          -- minutes since midnight
    kind   TEXT    NOT NULL,          -- `dto::NoticeKind`, as it serializes
    title  TEXT    NOT NULL,
    text   TEXT    NOT NULL,
    about  TEXT,                      -- the day it is about, ISO
    read   INTEGER NOT NULL DEFAULT 0
);
