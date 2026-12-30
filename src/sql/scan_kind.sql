SELECT id, kind, created_at, expires_at, raw FROM events
WHERE status = 'active' AND kind = ? AND created_at BETWEEN ? AND ?
ORDER BY created_at DESC, id
