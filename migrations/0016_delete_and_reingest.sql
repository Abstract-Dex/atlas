-- Deleting hides a document at once; a job then removes it from every store.
ALTER TABLE documents ADD COLUMN deleted_at timestamptz;

-- Passages and figures are built in generations. A document's generation is the live one;
-- re-ingest builds the next beside it, then swaps it in, so search never shows a gap or a mix.
ALTER TABLE documents ADD COLUMN generation int NOT NULL DEFAULT 0;
ALTER TABLE passages ADD COLUMN generation int NOT NULL DEFAULT 0;
ALTER TABLE figures ADD COLUMN generation int NOT NULL DEFAULT 0;
ALTER TABLE passages DROP CONSTRAINT passages_document_id_ordinal_key;
ALTER TABLE passages ADD CONSTRAINT passages_document_generation_ordinal UNIQUE (document_id, generation, ordinal);
ALTER TABLE figures DROP CONSTRAINT figures_document_id_ordinal_key;
ALTER TABLE figures ADD CONSTRAINT figures_document_generation_ordinal UNIQUE (document_id, generation, ordinal);

ALTER TABLE jobs DROP CONSTRAINT jobs_kind_check;
ALTER TABLE jobs ADD CONSTRAINT jobs_kind_check CHECK (kind IN ('ingest', 'recaption', 'reingest', 'delete'));

-- The same content may be uploaded again while a deleted copy waits for its job.
ALTER TABLE documents DROP CONSTRAINT documents_workspace_id_sha256_key;
CREATE UNIQUE INDEX documents_live_content ON documents (workspace_id, sha256) WHERE deleted_at IS NULL;
