//! 接続ごとの購読と頻度の制限。
//!
//! DO は休止するとメモリが消えるので、購読は WebSocket の attachment だけに置き、使うたびに読む。
//! 起動時の復元が要らず、メモリとの食い違いも起きない。

use serde::{Deserialize, Serialize};

use crate::event::Event;
use crate::filter::Filter;
use crate::limits::{MAX_ATTACHMENT_BYTES, MESSAGE_BURST, MESSAGES_PER_SECOND};

/// 構造化複製の見出しなどの分
const ATTACHMENT_OVERHEAD: usize = 64;

/// WebSocket の attachment に保存するもの
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Connection {
    /// 頻度の制限で、接続を区別するための番号
    pub id: u64,
    #[serde(rename = "s")]
    pub subscriptions: Vec<Subscription>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Subscription {
    pub id: String,
    /// 空なら何にも一致しない
    #[serde(rename = "f")]
    pub filters: Vec<Filter>,
}

impl Connection {
    /// 同じ購読 ID があれば消す
    pub fn remove(&mut self, id: &str) {
        self.subscriptions.retain(|s| s.id != id);
    }

    /// attachment に入れる文字列。上限を超えるときは None
    pub fn to_attachment(&self) -> Option<String> {
        let json = serde_json::to_string(self).ok()?;
        // V8 は、Latin-1 に収まる文字列を1文字1バイト、それ以外を2バイトで書き出す
        let bytes = if json.chars().all(|c| c <= '\u{ff}') {
            json.chars().count()
        } else {
            json.encode_utf16().count() * 2
        };
        (bytes + ATTACHMENT_OVERHEAD <= MAX_ATTACHMENT_BYTES).then_some(json)
    }

    pub fn matching(&self, event: &Event) -> impl Iterator<Item = &str> {
        self.subscriptions
            .iter()
            .filter(|s| s.filters.iter().any(|f| f.matches(event)))
            .map(|s| s.id.as_str())
    }
}

/// メッセージ頻度の制限（トークンバケット）。
/// メモリだけに置く。休止で消えても、休止するほど間が空けば満タンに戻っているので結果は変わらない
#[derive(Debug)]
pub struct RateLimit {
    tokens: f64,
    updated_ms: f64,
}

impl RateLimit {
    pub fn new(now_ms: f64) -> Self {
        Self {
            tokens: MESSAGE_BURST,
            updated_ms: now_ms,
        }
    }

    pub fn allow(&mut self, now_ms: f64) -> bool {
        let elapsed = (now_ms - self.updated_ms).max(0.0) / 1000.0;
        self.tokens = (self.tokens + elapsed * MESSAGES_PER_SECOND).min(MESSAGE_BURST);
        self.updated_ms = now_ms;
        let allowed = self.tokens >= 1.0;
        if allowed {
            self.tokens -= 1.0;
        }
        allowed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn connection(value: &str, count: usize) -> Connection {
        let filter = Filter {
            tags: [("t".to_owned(), vec![value.to_owned(); count])].into(),
            ..Filter::default()
        };
        Connection {
            id: 1,
            subscriptions: vec![Subscription {
                id: "sub".into(),
                filters: vec![filter],
            }],
        }
    }

    #[test]
    fn attachment_round_trips_within_the_limit() {
        let small = connection("x", 10);
        let json = small.to_attachment().unwrap();
        assert_eq!(serde_json::from_str::<Connection>(&json).unwrap(), small);
        assert!(connection("x", 4_000).to_attachment().is_some());
        assert!(connection("x", 4_200).to_attachment().is_none());
        // 日本語は1文字2バイトで数える
        assert!(connection("あ", 2_000).to_attachment().is_some());
        assert!(connection("あ", 2_100).to_attachment().is_none());
    }

    #[test]
    fn rate_limit_allows_bursts_and_refills() {
        let mut limit = RateLimit::new(0.0);
        assert_eq!((0..60).filter(|_| limit.allow(0.0)).count(), 50);
        assert_eq!((0..60).filter(|_| limit.allow(1_000.0)).count(), 10);
        assert_eq!((0..60).filter(|_| limit.allow(100_000.0)).count(), 50);
    }
}
