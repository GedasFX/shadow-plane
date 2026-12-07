-- When the clip's file was deleted from History, UTC like finished_at; null while it stands. The job
-- stays done, and `output` stays as the record of where the file was.
ALTER TABLE job ADD COLUMN deleted_at TEXT;
