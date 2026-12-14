-- Tags a user gives a document, for filtering in the Knowledge tab.
ALTER TABLE documents ADD COLUMN tags text[] NOT NULL DEFAULT '{}';
