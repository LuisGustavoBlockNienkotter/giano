-- Claude Code chats linked to a project (desktop app). The conversation itself stays in
-- the Claude Code session file of the computer that ran it (computer, cwd).

CREATE TABLE project_chats (
    id               INTEGER PRIMARY KEY,
    project_id       INTEGER NOT NULL REFERENCES projects(id),
    session_id       TEXT    NOT NULL UNIQUE,
    title            TEXT    NOT NULL,
    computer         TEXT    NOT NULL,
    cwd              TEXT    NOT NULL,
    created_at       TEXT    NOT NULL,
    last_activity_at TEXT    NOT NULL
);
CREATE INDEX project_chats_project ON project_chats (project_id, last_activity_at);
