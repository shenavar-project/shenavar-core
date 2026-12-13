-- Overtime permit requests («مجوز اضافه کار») as the system's archive lists them. They change no
-- figure; they are listed with their status. Still no credentials.
CREATE TABLE overtime_permits (
    id     TEXT    PRIMARY KEY,
    date   TEXT    NOT NULL,          -- ISO YYYY-MM-DD
    start  INTEGER NOT NULL,          -- minutes since midnight
    end    INTEGER NOT NULL,
    status TEXT    NOT NULL           -- Approved | Pending | Rejected
);

CREATE INDEX overtime_permits_date ON overtime_permits (date);
