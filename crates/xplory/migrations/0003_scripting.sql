CREATE SCHEMA IF NOT EXISTS scripting;

CREATE TABLE scripting.programs (
    id uuid PRIMARY KEY,
    name text NOT NULL UNIQUE,
    owner uuid NOT NULL,
    description text NOT NULL,
    source text NOT NULL,
    source_version text NOT NULL,
    saved_at timestamptz NOT NULL,
    removed_at timestamptz,
    version bigint NOT NULL
);
