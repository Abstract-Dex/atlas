-- Web access for the web research agent: off by default, with a Brave Search key sealed like the OpenRouter key.
ALTER TABLE workspaces ADD COLUMN web_access boolean NOT NULL DEFAULT false;
ALTER TABLE workspaces ADD COLUMN brave_key bytea;
-- A web source's address; passages and figures have none.
ALTER TABLE evidence ADD COLUMN url text;
