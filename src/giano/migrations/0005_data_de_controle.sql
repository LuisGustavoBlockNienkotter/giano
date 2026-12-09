-- Control date: a per-item date the user keeps for their own control (shown as DD/MM/YY
-- in the list). Set to today by the HTML export, or by hand. Not versioned: the only
-- UPDATE on items (its identity columns never change).

ALTER TABLE items ADD COLUMN control_date TEXT;
