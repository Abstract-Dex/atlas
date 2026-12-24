-- Materialize only the reader index. Historical summaries stay in their original threads.
CREATE TABLE legacy_messages (
    position INTEGER PRIMARY KEY, id TEXT UNIQUE, thread TEXT NOT NULL,
    role TEXT NOT NULL, content TEXT NOT NULL
);
INSERT INTO legacy_messages
SELECT key, value->>'id', value->>'conversation_id', value->>'role', value->>'content'
FROM legacy_manifest, json_each(snapshot, '$.messages');

CREATE TABLE legacy_documents (id TEXT PRIMARY KEY, sha256 TEXT NOT NULL);
INSERT INTO legacy_documents
SELECT value->>'id', value->>'sha256'
FROM legacy_manifest, json_each(snapshot, '$.documents');

CREATE TABLE legacy_anchors (
    turn TEXT, number INTEGER, page INTEGER, filename TEXT, sha256 TEXT, regions TEXT,
    PRIMARY KEY(turn, number)
);
INSERT INTO legacy_anchors
SELECT e.value->>'turn_id', e.value->>'number', e.value->>'page',
       d.id || '.pdf', d.sha256, e.value->>'regions'
FROM legacy_manifest, json_each(snapshot, '$.evidence') e
LEFT JOIN legacy_documents d ON d.id = e.value->>'document_id';
