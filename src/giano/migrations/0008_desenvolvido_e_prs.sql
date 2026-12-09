-- Status "developed" (Desenvolvido: done and waiting in a pull request, between "in
-- progress" and "done"), and pull requests linked to items. The status CHECK of
-- item_versions cannot be altered: the table is rebuilt (same ids, so item_fts and
-- item_version_tags stay linked; foreign keys are off while migrating).
-- item_prs is not versioned (like items.control_date): linking a PR is not a change
-- of the item's content (the status change it triggers is).

CREATE TABLE item_versions_new (
    id         INTEGER PRIMARY KEY,
    item_id    INTEGER NOT NULL REFERENCES items(id),
    rev_start  INTEGER NOT NULL,
    rev_end    INTEGER,
    title      TEXT    NOT NULL,
    type       TEXT    NOT NULL CHECK (type IN ('improvement', 'discussion', 'adjustment')),
    priority   TEXT    NOT NULL CHECK (priority IN ('critical', 'high', 'medium', 'low')),
    difficulty INTEGER NOT NULL CHECK (difficulty BETWEEN 1 AND 5),
    status     TEXT    NOT NULL CHECK (status IN
                   ('open', 'analysis', 'approved', 'in_progress', 'developed', 'done', 'discarded')),
    body       TEXT    NOT NULL DEFAULT '',
    archived   INTEGER NOT NULL DEFAULT 0 CHECK (archived IN (0, 1)),
    CHECK (rev_end IS NULL OR rev_end > rev_start)
);
INSERT INTO item_versions_new
    (id, item_id, rev_start, rev_end, title, type, priority, difficulty, status, body, archived)
    SELECT id, item_id, rev_start, rev_end, title, type, priority, difficulty, status, body, archived
    FROM item_versions;
DROP TABLE item_versions;
ALTER TABLE item_versions_new RENAME TO item_versions;
CREATE INDEX item_versions_by_item ON item_versions (item_id, rev_start);
CREATE UNIQUE INDEX item_versions_one_current ON item_versions (item_id) WHERE rev_end IS NULL;

CREATE TABLE item_prs (
    id         INTEGER PRIMARY KEY,
    item_id    INTEGER NOT NULL REFERENCES items(id),
    url        TEXT    NOT NULL,
    created_at TEXT    NOT NULL,
    UNIQUE (item_id, url)
);
