UPDATE events SET status = 'deleted', status_changed_by = ?
WHERE kind = ? AND d_tag = ? AND created_at <= ? AND status <> 'deleted'
