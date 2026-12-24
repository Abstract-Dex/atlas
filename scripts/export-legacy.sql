-- One snapshot of an offline restore. Pass -v workspace=<uuid> with -XAtq.
SET TIME ZONE 'UTC';
SELECT jsonb_build_object(
  'format', 1,
  'workspace', jsonb_build_object('id', w.id, 'name', w.name,
      'created_at', w.created_at, 'routing_policy', w.routing_policy,
      'monthly_cap', w.monthly_cap::text, 'web_access', w.web_access),
  'documents', ARRAY(SELECT to_jsonb(d) FROM documents d WHERE d.workspace_id=w.id
      AND d.deleted_at IS NULL ORDER BY d.id),
  'pool', ARRAY(SELECT to_jsonb(p) FROM pool_models p WHERE p.workspace_id=w.id ORDER BY p.model_id),
  'conversations', ARRAY(SELECT to_jsonb(c) FROM conversations c
      WHERE c.workspace_id=w.id ORDER BY c.created_at,c.id),
  'messages', ARRAY(SELECT to_jsonb(m) FROM messages m
      WHERE m.workspace_id=w.id ORDER BY m.created_at,m.id),
  'evidence', ARRAY(SELECT to_jsonb(e) || jsonb_build_object('regions', p.regions)
      FROM evidence e LEFT JOIN passages p ON p.workspace_id=w.id
        AND p.id=e.passage_id AND p.document_id=e.document_id
      WHERE e.workspace_id=w.id ORDER BY e.turn_id,e.number),
  'traces', ARRAY(SELECT to_jsonb(t) FROM trace_steps t
      WHERE t.workspace_id=w.id ORDER BY t.turn_id,t.position),
  'refusals', ARRAY(SELECT to_jsonb(r) FROM refusals r WHERE r.workspace_id=w.id ORDER BY r.id),
  'ledger', ARRAY(SELECT to_jsonb(l) || jsonb_build_object('cost',l.cost::text)
      FROM ledger_entries l WHERE l.workspace_id=w.id ORDER BY l.id),
  'total', (SELECT coalesce(sum(cost),0)::numeric(38,10)::text
      FROM ledger_entries WHERE workspace_id=w.id)
) FROM workspaces w WHERE w.id=:'workspace'::uuid;
