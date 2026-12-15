-- Keep one stable document per item. An empty folded value for nonempty
-- text defers tokenization. Its empty FTS row keeps external-content counts,
-- integrity checks and rebuilds correct even mid-stream. Existing documents
-- are already indexed and need no rewrite.
CREATE INDEX IF NOT EXISTS search_documents_live_idx
  ON search_documents(thread_id, turn_id) WHERE folded='' AND text<>'';

DROP TRIGGER IF EXISTS search_documents_update;
CREATE TRIGGER search_documents_update AFTER UPDATE ON search_documents
WHEN OLD.folded<>NEW.folded OR OLD.id<>NEW.id BEGIN
  INSERT INTO search_documents_fts(search_documents_fts, rowid, folded)
  VALUES('delete', OLD.id, OLD.folded);
  INSERT INTO search_documents_fts(rowid, folded) VALUES(NEW.id, NEW.folded);
END;

-- Item status and phase are independent (e.g. running commentary). A late
-- snapshot for a settled turn must never become a pending document.
DROP VIEW IF EXISTS search_history_projection;
CREATE VIEW search_history_projection AS
SELECT history_row, history_id, 'item:' || history_id AS document_key, thread_id, turn_id,
       item_id, kind, phase, body, source, created_at,
       kind='agentMessage'
       AND status NOT IN ('completed','failed','interrupted')
       AND EXISTS (SELECT 1 FROM thread_turns r
                   WHERE r.id=h.turn_id AND r.thread_id=h.thread_id
                     AND r.status='inProgress')
       AS streaming
FROM (
  SELECT i.rowid AS history_row, i.id AS history_id, i.thread_id, i.turn_id, i.item_id,
         json_extract(i.item_json,'$.kind') AS kind,
         COALESCE(json_extract(i.item_json,'$.status'),'') AS status,
         COALESCE(json_extract(i.item_json,'$.phase'),json_extract(i.item_json,'$.status'),'') AS phase,
         json_extract(i.item_json,'$.text') AS body, t.source,
         i.created_at
  FROM thread_history_items i JOIN threads t ON t.id=i.thread_id
  WHERE json_extract(i.item_json,'$.kind') IN ('userMessage','agentMessage')
) h;

DROP TRIGGER IF EXISTS search_history_insert;
CREATE TRIGGER search_history_insert AFTER INSERT ON thread_history_items BEGIN
  INSERT INTO search_documents(document_key,thread_id,turn_id,item_id,kind,phase,text,folded,created_at)
  SELECT document_key,thread_id,turn_id,item_id,kind,phase,search_body(body,kind,source),
         CASE WHEN streaming THEN '' ELSE search_fold(search_body(body,kind,source)) END, created_at
  FROM search_history_projection WHERE history_id=NEW.id AND search_body(body,kind,source) IS NOT NULL;
END;

DROP TRIGGER IF EXISTS search_history_update;
CREATE TRIGGER search_history_update AFTER UPDATE ON thread_history_items BEGIN
  -- A replacement can change kind or become hidden by import sanitization.
  DELETE FROM search_documents WHERE document_key='item:' || OLD.id
    AND (OLD.id<>NEW.id OR NOT EXISTS (
      SELECT 1 FROM search_history_projection WHERE history_id=NEW.id
        AND search_body(body,kind,source) IS NOT NULL));
  INSERT INTO search_documents(document_key,thread_id,turn_id,item_id,kind,phase,text,folded,created_at)
  SELECT document_key,thread_id,turn_id,item_id,kind,phase,search_body(body,kind,source),
         CASE WHEN streaming THEN '' ELSE search_fold(search_body(body,kind,source)) END, created_at
  FROM search_history_projection WHERE history_id=NEW.id AND search_body(body,kind,source) IS NOT NULL
  ON CONFLICT(document_key) DO UPDATE SET
    thread_id=excluded.thread_id, turn_id=excluded.turn_id, item_id=excluded.item_id,
    kind=excluded.kind, phase=excluded.phase, text=excluded.text,
    folded=excluded.folded, created_at=excluded.created_at;
END;

DROP TRIGGER IF EXISTS search_thread_source;
CREATE TRIGGER search_thread_source AFTER UPDATE OF source ON threads
WHEN NEW.source != OLD.source BEGIN
  DELETE FROM search_documents WHERE thread_id=NEW.id AND kind!='title';
  INSERT INTO search_documents(document_key,thread_id,turn_id,item_id,kind,phase,text,folded,created_at)
  SELECT document_key,thread_id,turn_id,item_id,kind,phase,search_body(body,kind,source),
         CASE WHEN streaming THEN '' ELSE search_fold(search_body(body,kind,source)) END, created_at
  FROM search_history_projection WHERE thread_id=NEW.id AND search_body(body,kind,source) IS NOT NULL
  ORDER BY history_row;
END;

-- Cancellation, failure and startup reconciliation can end streaming without
-- a final item event. Publish the last durable prefix in that same transaction.
DROP TRIGGER IF EXISTS search_turn_settle;
CREATE TRIGGER search_turn_settle AFTER UPDATE OF status ON thread_turns
WHEN OLD.status='inProgress' AND NEW.status<>'inProgress' BEGIN
  UPDATE search_documents SET folded=search_fold(text)
  WHERE thread_id=NEW.thread_id AND turn_id=NEW.id AND folded='' AND text<>'';
END;
