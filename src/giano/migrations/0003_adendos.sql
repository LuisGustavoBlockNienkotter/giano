-- Addenda: an addendum is an item of its own (own versions, status, revisions) that
-- keeps the number of the original item and adds a sub-number: MERC-33.1, MERC-33.2.
-- addendum = 0 is a normal item. SQLite cannot drop the old UNIQUE (project_id, number),
-- so the table is rebuilt (foreign keys are off while migrating).

CREATE TABLE items_new (
    id             INTEGER PRIMARY KEY,
    project_id     INTEGER NOT NULL REFERENCES projects(id),
    number         INTEGER NOT NULL,
    addendum       INTEGER NOT NULL DEFAULT 0 CHECK (addendum >= 0),
    source_note_id INTEGER REFERENCES notes(id) ON DELETE SET NULL,
    created_at     TEXT    NOT NULL,
    UNIQUE (project_id, number, addendum)
);
INSERT INTO items_new (id, project_id, number, addendum, source_note_id, created_at)
    SELECT id, project_id, number, 0, source_note_id, created_at FROM items;
DROP TABLE items;
ALTER TABLE items_new RENAME TO items;
