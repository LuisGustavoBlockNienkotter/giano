-- Archiving an item = a new version with archived = 1 (same content otherwise).

ALTER TABLE item_versions
    ADD COLUMN archived INTEGER NOT NULL DEFAULT 0 CHECK (archived IN (0, 1));
