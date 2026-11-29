CREATE TABLE IF NOT EXISTS exchange_history (
    event_id TEXT PRIMARY KEY,
    project_id INTEGER NOT NULL REFERENCES production_cycle(id),
    source_seq INTEGER NOT NULL,
    payload TEXT NOT NULL,
    event_hash TEXT NOT NULL UNIQUE,
    signature TEXT NOT NULL,
    public_key TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS exchange_history_project ON exchange_history(project_id, source_seq);
