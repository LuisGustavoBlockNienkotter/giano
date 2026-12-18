-- grupos de itens
--
-- Groups of items (GIANO-18): a name, a color of the fixed palette (`domain.GROUP_COLORS`,
-- stored by its English key), a Markdown description and, optionally, a difficulty and a
-- priority set by hand (NULL = automatic: the highest among the group's items). `number`
-- is sequential per project (G1, G2...).
--
-- Belonging to a group is NOT versioned (like item_prs and items.control_date: no
-- revision, the same at every revision). The primary key on group_items.item_id keeps
-- "one item, one group"; `position` is the order of the item in its group and `added_at`
-- when it joined (shown in the item's timeline).

CREATE TABLE item_groups (
    id          INTEGER PRIMARY KEY,
    project_id  INTEGER NOT NULL REFERENCES projects(id),
    number      INTEGER NOT NULL,
    name        TEXT    NOT NULL,
    color       TEXT    NOT NULL,
    description TEXT    NOT NULL DEFAULT '',
    difficulty  INTEGER CHECK (difficulty IS NULL OR difficulty BETWEEN 1 AND 5),
    priority    TEXT    CHECK (priority IS NULL OR priority IN ('critical', 'high', 'medium', 'low')),
    archived    INTEGER NOT NULL DEFAULT 0 CHECK (archived IN (0, 1)),
    created_at  TEXT    NOT NULL,
    UNIQUE (project_id, number)
);

CREATE TABLE group_items (
    item_id  INTEGER PRIMARY KEY REFERENCES items(id),
    group_id INTEGER NOT NULL REFERENCES item_groups(id),
    position INTEGER NOT NULL,
    added_at TEXT    NOT NULL
);
CREATE INDEX group_items_by_group ON group_items (group_id, position);
