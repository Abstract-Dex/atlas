-- Figure captioning: a caption becomes a passage of kind 'figure', anchored to the figure's region.
ALTER TABLE passages ADD COLUMN kind text NOT NULL DEFAULT 'passage' CHECK (kind IN ('passage', 'figure'));
ALTER TABLE passages ADD COLUMN figure_id uuid REFERENCES figures ON DELETE CASCADE;
CREATE UNIQUE INDEX passages_figure ON passages (figure_id) WHERE figure_id IS NOT NULL;
-- The generated caption.
ALTER TABLE figures ADD COLUMN caption text;
-- How captioning went, as the Pipeline tab shows it: how many were captioned, or why it was skipped.
ALTER TABLE documents ADD COLUMN captioning text;

-- What a job does: ingest a document, or caption its figures again.
ALTER TABLE jobs ADD COLUMN kind text NOT NULL DEFAULT 'ingest' CHECK (kind IN ('ingest', 'recaption'));
