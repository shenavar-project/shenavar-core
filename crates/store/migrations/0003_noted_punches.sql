-- Times the user noted on this machine: today's arrival and departure (device punches reach the
-- server a day late) and remote days (no access to the system away from the office). Never sent
-- anywhere; used for a day only while the server has no punch for it.
CREATE TABLE noted_punches (
    date TEXT    NOT NULL,            -- ISO YYYY-MM-DD
    at   INTEGER NOT NULL,            -- minutes since midnight
    kind TEXT    NOT NULL,            -- In | Out
    PRIMARY KEY (date, kind)
);

-- The typed arrival used to be one `sync_state` row, "YYYY-MM-DD,minutes".
INSERT INTO noted_punches (date, at, kind)
SELECT substr(value, 1, instr(value, ',') - 1), CAST(substr(value, instr(value, ',') + 1) AS INTEGER), 'In'
FROM sync_state WHERE key = 'typed_arrival' AND instr(value, ',') > 0;

DELETE FROM sync_state WHERE key = 'typed_arrival';
