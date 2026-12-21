CREATE SCHEMA IF NOT EXISTS reading;

CREATE TABLE reading.reads (
    id uuid PRIMARY KEY,
    key_id uuid NOT NULL,
    address text NOT NULL,
    parts text[] NOT NULL,
    via text NOT NULL,
    request_hash text,
    outcome text NOT NULL,
    step text,
    final_address text,
    status integer,
    content_digest text,
    content_bytes bigint,
    failure_code text,
    failure_detail text,
    source_read_id uuid,
    cost bigint NOT NULL,
    elapsed_ms bigint NOT NULL,
    trace jsonb NOT NULL,
    recorded_at timestamptz NOT NULL,
    version bigint NOT NULL
);

CREATE INDEX reads_by_key ON reading.reads (key_id, id DESC);
CREATE INDEX reads_by_request ON reading.reads (request_hash, recorded_at DESC) WHERE outcome = 'resolved';
CREATE INDEX reads_by_time ON reading.reads (recorded_at);
CREATE INDEX reads_by_content ON reading.reads (content_digest) WHERE content_digest IS NOT NULL;
