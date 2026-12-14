-- Workspaces: the boundary that owns everything else (ADR 0001).
CREATE TABLE workspaces (
    id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    user_id uuid NOT NULL REFERENCES users ON DELETE CASCADE,
    name text NOT NULL,
    -- XChaCha20-Poly1305 under the app key: nonce followed by ciphertext.
    openrouter_key bytea NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now()
);

-- The workspace each session is looking at.
ALTER TABLE sessions ADD COLUMN workspace_id uuid REFERENCES workspaces ON DELETE SET NULL;
