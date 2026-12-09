ALTER TABLE import_job ADD COLUMN title TEXT;
ALTER TABLE import_job ADD COLUMN stage_id TEXT;
ALTER TABLE import_job ADD COLUMN last_error TEXT;
CREATE INDEX import_job_state ON import_job(state);
