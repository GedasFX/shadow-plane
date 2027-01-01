-- Which host a link is on; the links from before are Zipline's.
ALTER TABLE share_link ADD COLUMN host TEXT NOT NULL DEFAULT 'zipline';
