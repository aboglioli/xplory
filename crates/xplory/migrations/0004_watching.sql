CREATE SCHEMA IF NOT EXISTS watching;

CREATE TABLE watching.watches (
    id uuid PRIMARY KEY,
    owner uuid NOT NULL,
    name text NOT NULL,
    address text NOT NULL,
    request jsonb NOT NULL,
    condition jsonb NOT NULL,
    every_minutes integer NOT NULL,
    notify text[] NOT NULL,
    last_observation jsonb,
    noticed_observation jsonb,
    last_checked_at timestamptz,
    failures integer NOT NULL,
    last_failure text,
    due_notice jsonb,
    paused_because text,
    created_at timestamptz NOT NULL,
    next_check_at timestamptz NOT NULL,
    removed_at timestamptz,
    version bigint NOT NULL
);

CREATE INDEX watches_by_owner ON watching.watches (owner, created_at) WHERE removed_at IS NULL;
CREATE INDEX watches_due ON watching.watches (next_check_at)
    WHERE removed_at IS NULL AND paused_because IS NULL;
CREATE INDEX watches_with_a_notice ON watching.watches (next_check_at) WHERE due_notice IS NOT NULL;

CREATE TABLE watching.checks (
    id uuid PRIMARY KEY,
    watch_id uuid NOT NULL REFERENCES watching.watches (id),
    read_id text,
    verdict text,
    observation jsonb,
    failure text,
    is_notice_due boolean NOT NULL,
    checked_at timestamptz NOT NULL
);

CREATE INDEX checks_by_watch ON watching.checks (watch_id, id DESC);
