-- When the user last changed what they keep about a day, so that the phone and the desktop can hold
-- the same (docs/superpowers/specs/2026-12-29-lan-sync-design.md). A row here with no value in its own
-- table is a deletion; a value with no row is from before this table. Cleared on sign-out with the rest.
CREATE TABLE day_changes (
    kind TEXT    NOT NULL,            -- note | skipped | noted | remote (its value is in the config)
    date TEXT    NOT NULL,            -- ISO YYYY-MM-DD
    at   INTEGER NOT NULL,            -- ms since 1970
    PRIMARY KEY (kind, date)
);
