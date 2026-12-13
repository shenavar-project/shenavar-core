-- What else the server reports: its work calendar and its own daily figures. Still no credentials.
CREATE TABLE work_calendar (
    date    TEXT    PRIMARY KEY,      -- ISO YYYY-MM-DD
    workday INTEGER NOT NULL          -- 1 = workday, 0 = «تعطیل رسمی» (weekends and holidays)
);

-- The system's daily result («کارکرد روزانه»), gross: deficit and overtime are never netted.
CREATE TABLE system_days (
    date     TEXT    PRIMARY KEY,
    presence INTEGER NOT NULL,        -- minutes
    leave    INTEGER NOT NULL,
    mission  INTEGER NOT NULL,
    overtime INTEGER NOT NULL,
    deficit  INTEGER NOT NULL
);
