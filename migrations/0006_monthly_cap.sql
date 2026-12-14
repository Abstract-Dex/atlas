-- The most a workspace may spend on model calls in a calendar month (UTC); NULL means no cap.
ALTER TABLE workspaces ADD COLUMN monthly_cap numeric(20, 10) CHECK (monthly_cap >= 0);

-- Calls the Decision Gateway refused: over the monthly cap, or no pool model could serve them.
CREATE TABLE refusals (
    id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    workspace_id uuid NOT NULL REFERENCES workspaces ON DELETE CASCADE,
    created_at timestamptz NOT NULL DEFAULT now(),
    kind text NOT NULL CHECK (kind IN ('cap', 'unservable')),
    agent_role text NOT NULL,
    detail text NOT NULL
);
CREATE INDEX refusals_workspace_time ON refusals (workspace_id, created_at);
