SELECT e.id FROM tags AS t CROSS JOIN events AS e ON e.id = t.event_id
WHERE t.name = 'a' AND t.value = ? AND t.created_at >= ? AND e.kind = 5
LIMIT 1
