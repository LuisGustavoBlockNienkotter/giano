-- arquivamento_automatico
--
-- Automatic archiving of a project's done items (GIANO-4). auto_archive_days is how long an
-- item stays "Concluído" before it is archived automatically (7, 15, 30, 90 or 180 days);
-- NULL = off (only manual archiving). Shared by every computer, not versioned.

ALTER TABLE projects ADD COLUMN auto_archive_days INTEGER
    CHECK (auto_archive_days IS NULL OR auto_archive_days IN (7, 15, 30, 90, 180));
