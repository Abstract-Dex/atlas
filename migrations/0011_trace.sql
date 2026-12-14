-- The agent run a model call served: the id of the run's routing decision.
ALTER TABLE ledger_entries ADD COLUMN run_id uuid;
CREATE INDEX ledger_entries_run ON ledger_entries (run_id);

-- The trace of each turn: its agent runs and tool calls, nested, in the order they began.
-- An agent step's id is its run's id, so its model, tokens and cost come from the ledger.
CREATE TABLE trace_steps (
    id uuid PRIMARY KEY,
    turn_id uuid NOT NULL REFERENCES messages ON DELETE CASCADE,
    workspace_id uuid NOT NULL REFERENCES workspaces ON DELETE CASCADE,
    parent_id uuid REFERENCES trace_steps ON DELETE CASCADE,
    position int NOT NULL,
    depth int NOT NULL,
    kind text NOT NULL CHECK (kind IN ('agent', 'tool')),
    -- The agent's role, or the tool's name.
    name text NOT NULL,
    -- An agent's routing reason, or a tool's arguments.
    detail text NOT NULL,
    -- The model an agent was routed to.
    model text,
    -- What a tool returned or an agent noted, or why the step failed.
    outcome text,
    status text NOT NULL CHECK (status IN ('running', 'done', 'failed')),
    started_at timestamptz NOT NULL DEFAULT now(),
    finished_at timestamptz,
    UNIQUE (turn_id, position)
);
