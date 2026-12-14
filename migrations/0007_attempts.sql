-- Each attempt of a call has its own entry: how it was reached, and how it failed if it did.
ALTER TABLE ledger_entries
    ADD COLUMN step text NOT NULL DEFAULT 'routed' CHECK (step IN ('routed', 'fallback', 'escalation')),
    ADD COLUMN error text;
