-- 受け取ったイベント。行は消さず、status を変えて配信を止める
CREATE TABLE events (
  id TEXT PRIMARY KEY,
  kind INTEGER NOT NULL,
  created_at INTEGER NOT NULL,
  d_tag TEXT,                     -- 最新の1件だけを配信する kind でなければ NULL
  expires_at INTEGER,
  status TEXT NOT NULL CHECK (status IN ('active', 'replaced', 'deleted')),
  status_changed_by TEXT,         -- 置き換え・削除の原因になったイベントの id
  tags_indexed INTEGER NOT NULL,  -- 0 なら tags 表に入れていない
  raw TEXT NOT NULL,              -- 受け取ったイベントの JSON（標準の7項目）
  received_at INTEGER NOT NULL
);

-- 索引の更新も書き込み行数に数えられるので、配信に使う索引は active の行だけにする
CREATE INDEX events_active_time ON events (created_at DESC, id) WHERE status = 'active';
CREATE INDEX events_active_kind ON events (kind, created_at DESC, id) WHERE status = 'active';
CREATE INDEX events_active_unindexed ON events (created_at DESC, id) WHERE status = 'active' AND tags_indexed = 0;
CREATE INDEX events_version ON events (kind, d_tag, created_at DESC, id) WHERE d_tag IS NOT NULL;

-- 1文字のタグの、最初の値だけ。新しい順に読んで途中で止められるように、created_at も持つ
CREATE TABLE tags (
  name TEXT NOT NULL,
  value TEXT NOT NULL,
  created_at INTEGER NOT NULL,
  event_id TEXT NOT NULL,
  PRIMARY KEY (name, value, created_at DESC, event_id)
) WITHOUT ROWID;
