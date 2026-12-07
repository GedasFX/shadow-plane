-- The scores of the finished encode, null until measured (or when it couldn't be).
ALTER TABLE job ADD COLUMN vmaf_mean REAL;
ALTER TABLE job ADD COLUMN vmaf_p1 REAL;

-- The job that made the measurement; null for imported ones and once the job is gone: a measurement
-- outlives its clip.
ALTER TABLE quality_measurement ADD COLUMN job_id INTEGER REFERENCES job (id) ON DELETE SET NULL;
