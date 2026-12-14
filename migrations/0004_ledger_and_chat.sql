-- The ledger: the permanent record of every model call.
CREATE TABLE ledger_entries (
    id uuid PRIMARY KEY,
    workspace_id uuid NOT NULL REFERENCES workspaces ON DELETE CASCADE,
    created_at timestamptz NOT NULL DEFAULT now(),
    model text NOT NULL,
    prompt_tokens integer NOT NULL,
    completion_tokens integer NOT NULL,
    -- USD, as OpenRouter reports it in usage.cost.
    cost numeric(20, 10) NOT NULL,
    -- What the call served: chat (a conversation turn), ingestion (a document) or routing (another call).
    purpose text NOT NULL CHECK (purpose IN ('chat', 'ingestion', 'routing')),
    -- The turn, the document, or the ledger entry of the call this one routed.
    origin_id uuid NOT NULL,
    task_type text NOT NULL,
    agent_role text NOT NULL,
    tier text NOT NULL,
    reason text NOT NULL
);
CREATE INDEX ledger_entries_workspace_time ON ledger_entries (workspace_id, created_at);
CREATE INDEX ledger_entries_origin ON ledger_entries (origin_id);

-- Conversations are private to the user who started them.
CREATE TABLE conversations (
    id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    workspace_id uuid NOT NULL REFERENCES workspaces ON DELETE CASCADE,
    user_id uuid NOT NULL REFERENCES users ON DELETE CASCADE,
    title text NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now()
);

-- A user message followed by its assistant reply; the reply's id identifies the turn.
CREATE TABLE messages (
    id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    conversation_id uuid NOT NULL REFERENCES conversations ON DELETE CASCADE,
    workspace_id uuid NOT NULL REFERENCES workspaces ON DELETE CASCADE,
    role text NOT NULL CHECK (role IN ('user', 'assistant')),
    content text NOT NULL DEFAULT '',
    status text NOT NULL DEFAULT 'done' CHECK (status IN ('pending', 'running', 'done', 'failed')),
    error text,
    created_at timestamptz NOT NULL DEFAULT clock_timestamp()
);
CREATE INDEX messages_conversation ON messages (conversation_id, created_at);
