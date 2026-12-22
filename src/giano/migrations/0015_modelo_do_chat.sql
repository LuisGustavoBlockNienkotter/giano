-- modelo do chat
--
-- Runs once, in its own transaction, with foreign keys off (checked with
-- PRAGMA foreign_key_check before the commit). Never edit a released migration:
-- add a new one. The SQL must work on SQLite and Turso (libSQL).

--
-- Model of a chat (GIANO-29, desktop only): the Claude model chosen for the chat (an alias
-- such as 'sonnet' or a model id), passed with --model when the session starts or resumes.
-- NULL = Claude Code's default model.

ALTER TABLE project_chats ADD COLUMN model TEXT;
