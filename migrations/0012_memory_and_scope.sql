-- A conversation's Scope: the documents it is limited to, fixed when it starts. NULL means the whole workspace.
ALTER TABLE conversations ADD COLUMN scope uuid[];
-- Conversation memory: a summary of the oldest messages, and how many of its answered messages it covers.
ALTER TABLE conversations ADD COLUMN summary text NOT NULL DEFAULT '';
ALTER TABLE conversations ADD COLUMN summarized int NOT NULL DEFAULT 0;
