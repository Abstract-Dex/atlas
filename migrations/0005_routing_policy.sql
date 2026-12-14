-- Each workspace's routing policy: cheapest, balanced or best_quality.
ALTER TABLE workspaces ADD COLUMN routing_policy text NOT NULL DEFAULT 'balanced'
    CHECK (routing_policy IN ('cheapest', 'balanced', 'best_quality'));

-- A Jev call routes another call, so it has no task type or tier of its own.
ALTER TABLE ledger_entries ALTER COLUMN task_type DROP NOT NULL, ALTER COLUMN tier DROP NOT NULL;
