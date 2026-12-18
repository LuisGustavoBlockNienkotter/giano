-- prs e chats de grupos
--
-- Pull requests linked to a group of items (GIANO-18.2): "Desenvolver grupo" makes ONE PR
-- for every item of the group, linked here. Like item_prs (V8/V9) it is not versioned: the
-- link is no revision (the status change to "Desenvolvido" it triggers is), and the status
-- last read from GitHub is kept the same way (state/merged_at/checked_at). The items of the
-- group show these PRs as their own (indicator, filter, timeline), read through group_items.
--
-- project_chats.group_id: the chat that develops a group (reopened from the group screen).
-- NULL = a chat of the project only. Deleting a group unlinks its chats (they stay).

CREATE TABLE group_prs (
    id         INTEGER PRIMARY KEY,
    group_id   INTEGER NOT NULL REFERENCES item_groups(id),
    url        TEXT    NOT NULL,
    created_at TEXT    NOT NULL,
    state      TEXT    CHECK (state IN ('open', 'merged', 'closed')),
    merged_at  TEXT,
    checked_at TEXT,
    UNIQUE (group_id, url)
);

ALTER TABLE project_chats ADD COLUMN group_id INTEGER REFERENCES item_groups(id);
