-- The evidence set of each turn: what the agents' tools returned, numbered as the answer cites it.
CREATE TABLE evidence (
    turn_id uuid NOT NULL REFERENCES messages ON DELETE CASCADE,
    workspace_id uuid NOT NULL REFERENCES workspaces ON DELETE CASCADE,
    -- The number the answer cites it by: [1], [2], …
    number int NOT NULL,
    kind text NOT NULL CHECK (kind IN ('passage', 'figure', 'web')),
    document_id uuid,
    passage_id uuid,
    -- The document's filename, or the web page's title.
    title text NOT NULL,
    page int,
    text text NOT NULL,
    PRIMARY KEY (turn_id, number)
);

-- Shown under an answer whose invalid citations were removed.
ALTER TABLE messages ADD COLUMN warning text;
