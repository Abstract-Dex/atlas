-- Documents, identified by their content within a workspace (see GLOSSARY.md).
CREATE TABLE documents (
    id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    workspace_id uuid NOT NULL REFERENCES workspaces ON DELETE CASCADE,
    sha256 text NOT NULL,
    filename text NOT NULL,
    size_bytes bigint NOT NULL,
    storage_key text NOT NULL,
    -- uploaded, converting, chunking, … as `documents::Stage` names them; failed when the job gave up.
    stage text NOT NULL DEFAULT 'uploaded',
    stage_started_at timestamptz NOT NULL DEFAULT now(),
    -- Milliseconds spent in each finished stage, by stage name.
    timings jsonb NOT NULL DEFAULT '{}',
    error text,
    page_count int,
    passage_count int,
    created_at timestamptz NOT NULL DEFAULT now(),
    UNIQUE (workspace_id, sha256)
);

CREATE TABLE pages (
    document_id uuid NOT NULL REFERENCES documents ON DELETE CASCADE,
    number int NOT NULL,
    width double precision NOT NULL,
    height double precision NOT NULL,
    PRIMARY KEY (document_id, number)
);

CREATE TABLE passages (
    id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    document_id uuid NOT NULL REFERENCES documents ON DELETE CASCADE,
    workspace_id uuid NOT NULL REFERENCES workspaces ON DELETE CASCADE,
    ordinal int NOT NULL,
    text text NOT NULL,
    headings text[] NOT NULL,
    -- [{page, left, top, right, bottom}], boxes as fractions of the page from its top-left corner.
    regions jsonb NOT NULL,
    UNIQUE (document_id, ordinal)
);

CREATE TABLE figures (
    id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    document_id uuid NOT NULL REFERENCES documents ON DELETE CASCADE,
    workspace_id uuid NOT NULL REFERENCES workspaces ON DELETE CASCADE,
    ordinal int NOT NULL,
    region jsonb NOT NULL,
    -- The caption printed in the document, if docling found one.
    printed_caption text,
    image_key text,
    UNIQUE (document_id, ordinal)
);

-- The ingestion queue; workers claim jobs with FOR UPDATE SKIP LOCKED.
CREATE TABLE jobs (
    id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    document_id uuid NOT NULL REFERENCES documents ON DELETE CASCADE,
    state text NOT NULL DEFAULT 'queued' CHECK (state IN ('queued', 'running', 'done', 'failed')),
    attempts int NOT NULL DEFAULT 0,
    run_after timestamptz NOT NULL DEFAULT now(),
    started_at timestamptz,
    last_error text,
    created_at timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX jobs_ready ON jobs (run_after) WHERE state IN ('queued', 'running');
