-- status_dos_prs
--
-- The status of each linked pull request as last read from GitHub (the desktop app asks
-- `gh` when a project opens, on F5 and every few minutes while a PR is open). Stored here
-- so every computer sees it and the list needs no network to draw. Like the link itself,
-- it is not versioned: updating it is no revision.
--   state      NULL = never read (or not a GitHub PR); 'open', 'merged' or 'closed'
--              (closed without merge)
--   merged_at  when GitHub merged it (ISO 8601), NULL otherwise
--   checked_at when it was last read

ALTER TABLE item_prs ADD COLUMN state TEXT CHECK (state IN ('open', 'merged', 'closed'));
ALTER TABLE item_prs ADD COLUMN merged_at TEXT;
ALTER TABLE item_prs ADD COLUMN checked_at TEXT;
