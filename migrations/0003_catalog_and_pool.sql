-- The catalog: every model OpenRouter offers, as last fetched. Install-wide, not workspace data.
CREATE TABLE catalog_models (
    id text PRIMARY KEY,
    name text NOT NULL,
    -- USD per token, as OpenRouter lists them.
    prompt_price double precision NOT NULL,
    completion_price double precision NOT NULL,
    context_length integer NOT NULL,
    tools boolean NOT NULL,
    vision boolean NOT NULL,
    expiration_date date,
    -- False once a refresh no longer finds the model; kept so pools can show it as unavailable.
    listed boolean NOT NULL DEFAULT true,
    fetched_at timestamptz NOT NULL DEFAULT now()
);

-- Each workspace's pool: the only models its calls may use.
CREATE TABLE pool_models (
    workspace_id uuid NOT NULL REFERENCES workspaces ON DELETE CASCADE,
    model_id text NOT NULL REFERENCES catalog_models,
    tier_pin text CHECK (tier_pin IN ('small', 'medium', 'large')),
    PRIMARY KEY (workspace_id, model_id)
);
