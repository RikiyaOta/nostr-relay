//! 上限。無料枠の中で動かすための値（NIP-11 でも公開する）

pub const MAX_MESSAGE_BYTES: usize = 1024 * 1024;
pub const MAX_SUBSCRIPTIONS: usize = 20;
pub const MAX_FILTERS: usize = 10;
pub const MAX_SUBSCRIPTION_ID_CHARS: usize = 64;
/// `limit` の最大値。指定がないときの既定値も同じ
pub const MAX_LIMIT: usize = 500;
pub const MAX_CONNECTIONS: usize = 100;
/// 1接続のメッセージ頻度（1秒あたりの平均と、瞬間の上限）
pub const MESSAGES_PER_SECOND: f64 = 10.0;
pub const MESSAGE_BURST: f64 = 50.0;
/// `created_at` に許す、未来へのずれ（秒）
pub const MAX_FUTURE_SECONDS: u64 = 15 * 60;
/// これより多くのタグを持つイベントは tags 表に入れない（書き込み行数を抑えるため）
pub const MAX_INDEXED_TAGS: usize = 100;
/// WebSocket の attachment の上限（Cloudflare の制限）
pub const MAX_ATTACHMENT_BYTES: usize = 16_384;
