-- chats arquivados
--
-- Runs once, in its own transaction, with foreign keys off (checked with
-- PRAGMA foreign_key_check before the commit). Never edit a released migration:
-- add a new one. The SQL must work on SQLite and Turso (libSQL).

--
-- Archived chats (GIANO-21): a chat taken out of the chat sidebar of the desktop app. Only
-- the Giano's view: the Claude Code session (its .jsonl) is not touched. Not versioned (like
-- PRs and groups). NULL = active; sending a message in an archived chat unarchives it.

ALTER TABLE project_chats ADD COLUMN archived_at TEXT;
