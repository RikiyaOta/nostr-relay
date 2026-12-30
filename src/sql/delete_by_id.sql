UPDATE events SET status = 'deleted', status_changed_by = ?
WHERE id = ? AND kind <> 5 AND status <> 'deleted'
