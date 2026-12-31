SELECT id, created_at FROM events
WHERE kind = ? AND d_tag = ?
ORDER BY created_at DESC, id
LIMIT 1
