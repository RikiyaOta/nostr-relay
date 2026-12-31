SELECT e.id, e.kind, e.created_at, e.expires_at, e.raw
FROM tags AS t CROSS JOIN events AS e ON e.id = t.event_id
WHERE t.name = ? AND t.value = ? AND t.created_at BETWEEN ? AND ? AND e.status = 'active'
ORDER BY t.created_at DESC, t.event_id
