CREATE SCHEMA IF NOT EXISTS access;

CREATE TABLE access.keys (
    id uuid PRIMARY KEY,
    name text NOT NULL,
    prefix text NOT NULL UNIQUE,
    token_hash text NOT NULL,
    capabilities text[] NOT NULL,
    profiles text[] NOT NULL,
    requests_per_minute integer NOT NULL,
    concurrent_requests integer NOT NULL,
    daily_cost bigint NOT NULL,
    expires_at timestamptz,
    issued_at timestamptz NOT NULL,
    revoked_at timestamptz,
    version bigint NOT NULL
);

CREATE TABLE access.daily_cost (
    key_id uuid NOT NULL,
    day date NOT NULL,
    spent bigint NOT NULL,
    PRIMARY KEY (key_id, day)
);
