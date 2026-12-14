-- API keys: each belongs to one workspace. Only an argon2 hash of the secret part is stored.
CREATE TABLE api_keys (
    id uuid PRIMARY KEY,
    workspace_id uuid NOT NULL REFERENCES workspaces ON DELETE CASCADE,
    name text NOT NULL,
    secret_hash text NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    revoked_at timestamptz
);
CREATE INDEX api_keys_workspace ON api_keys (workspace_id);

-- The pool model a turn was pinned to by the override, if it was.
ALTER TABLE messages ADD COLUMN pinned_model text;
