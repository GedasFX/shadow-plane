-- The links a clip was shared as. They stay when its file is encoded again or deleted: the host keeps
-- the old one.
CREATE TABLE share_link (
  id INTEGER PRIMARY KEY,
  job_id INTEGER NOT NULL REFERENCES job (id) ON DELETE CASCADE,
  url TEXT NOT NULL,
  created_at TEXT NOT NULL -- UTC, RFC 3339
) STRICT;
