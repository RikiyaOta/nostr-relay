UPDATE events SET status = 'replaced', status_changed_by = ?
WHERE id = ? AND status = 'active'
