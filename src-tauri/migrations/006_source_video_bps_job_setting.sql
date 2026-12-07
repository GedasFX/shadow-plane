-- The index is a cache: dropping it only costs a rescan. video_bps comes from ffprobe, so every file
-- is probed again once.
DROP TABLE source;

CREATE TABLE source (
  path TEXT PRIMARY KEY, -- relative to the library folder, '/' between parts, as in decision.source
  size INTEGER NOT NULL,
  modified_ms INTEGER NOT NULL,
  duration_s REAL NOT NULL,
  width INTEGER NOT NULL,
  height INTEGER NOT NULL,
  fps REAL NOT NULL,
  video_bps INTEGER NOT NULL, -- the video stream's bit rate
  binned INTEGER NOT NULL DEFAULT 0 CHECK (binned IN (0, 1))
) STRICT;

-- What the encode used; null until it starts.
ALTER TABLE job ADD COLUMN encoder TEXT;
ALTER TABLE job ADD COLUMN setting REAL;
