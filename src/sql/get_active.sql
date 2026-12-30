SELECT id, kind, created_at, expires_at, raw FROM events
WHERE id = ? AND status = 'active'
