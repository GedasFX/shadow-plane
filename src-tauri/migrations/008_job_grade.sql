-- How the measured encode sits against its quality band, null until measured (or when it couldn't be),
-- and the setting a re-encode would try; null when there is none.
ALTER TABLE job ADD COLUMN grade TEXT CHECK (grade IN ('green', 'low', 'high'));
ALTER TABLE job ADD COLUMN next_setting REAL;
