-- eventos dos itens
--
-- Runs once, in its own transaction, with foreign keys off (checked with
-- PRAGMA foreign_key_check before the commit). Never edit a released migration:
-- add a new one. The SQL must work on SQLite and Turso (libSQL).

--
-- History by milestones (GIANO-23): a revision is a milestone (the project's open revision
-- collects every change of the day and closes at the turn of the day, on an export, by hand
-- or on a new version), and item_events is a light log of what happened to each item, with
-- no copy of its content. It is written on every change, even when the version of the open
-- revision is rewritten or dropped (an item back to what it was): it records what happened,
-- not the state. Not versioned; never updated.
--   kind:     created | status | archived | restored | edited
--   from_status / to_status: the statuses of a 'status' event (to_status also on 'created')
--   source:   who made the change (manual, chat, pr, export, auto_archive, repo_check, cli)
--   revision: number of the project's revision the change went into

CREATE TABLE item_events (
    id          INTEGER PRIMARY KEY,
    item_id     INTEGER NOT NULL REFERENCES items(id),
    at          TEXT    NOT NULL,
    kind        TEXT    NOT NULL
                CHECK (kind IN ('created', 'status', 'archived', 'restored', 'edited')),
    from_status TEXT,
    to_status   TEXT,
    source      TEXT    NOT NULL DEFAULT 'manual'
                CHECK (source IN ('manual', 'chat', 'pr', 'export', 'auto_archive',
                                  'repo_check', 'cli')),
    revision    INTEGER NOT NULL
);
CREATE INDEX item_events_by_item ON item_events (item_id, revision);
