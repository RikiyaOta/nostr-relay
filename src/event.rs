//! イベントの形と、受け入れるかどうかの判定（NIP-01 / 40 / 70）

use std::collections::BTreeSet;

use nostr::event::Event as SignedEvent;
use serde::{Deserialize, Serialize};

use crate::limits::{MAX_FUTURE_SECONDS, MAX_INDEXED_TAGS};

pub const KIND_DELETION: u16 = 5;
const KIND_VANISH: u16 = 62;

/// NIP-01 の標準の7項目。これ以外の項目は、受け取っても捨てる
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Event {
    pub id: String,
    pub pubkey: String,
    pub created_at: u64,
    pub kind: u16,
    pub tags: Vec<Vec<String>>,
    pub content: String,
    pub sig: String,
}

impl Event {
    /// 形式・id・署名を確かめて読む
    pub fn parse(value: &serde_json::Value) -> Result<Self, &'static str> {
        let event = Self::deserialize(value).map_err(|_| "invalid: malformed event")?;
        if !is_hex(&event.id, 64) || !is_hex(&event.pubkey, 64) || !is_hex(&event.sig, 128) {
            return Err("invalid: id, pubkey and sig must be lowercase hex");
        }
        let signed =
            SignedEvent::from_json(event.to_json()).map_err(|_| "invalid: malformed event")?;
        if !signed.verify_id() {
            return Err("invalid: event id does not match");
        }
        if !signed.verify_signature() {
            return Err("invalid: bad signature");
        }
        Ok(event)
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string(self).expect("文字列と数値だけなので失敗しない")
    }

    /// 署名の正しいイベントを受け入れるか。拒否するなら理由を返す（仕様3章の2〜5）
    pub fn check(&self, owner: &str, now: u64) -> Result<(), &'static str> {
        if self.pubkey != owner {
            return Err("restricted: only the owner of this relay can write");
        }
        if self
            .tags
            .iter()
            .any(|t| t.first().is_some_and(|n| n == "-"))
        {
            return Err("blocked: protected events are not accepted");
        }
        if self.kind == KIND_VANISH {
            return Err("blocked: request to vanish (NIP-62) is not supported");
        }
        if self.created_at > now + MAX_FUTURE_SECONDS {
            return Err("invalid: created_at is too far in the future");
        }
        if is_expired(self.expires_at(), now) {
            return Err("invalid: event has expired");
        }
        Ok(())
    }

    pub fn is_ephemeral(&self) -> bool {
        (20_000..30_000).contains(&self.kind)
    }

    /// 最新の1件だけを配信するイベントなら、kind の中での区別（`d` タグ）を返す。
    /// kind ごとに1件のものは空文字になる
    pub fn d_tag(&self) -> Option<&str> {
        match self.kind {
            0 | 3 | 10_000..20_000 => Some(""),
            30_000..40_000 => Some(self.tag_values("d").next().unwrap_or("")),
            _ => None,
        }
    }

    /// `a` タグで指すときの値
    pub fn address(&self) -> Option<String> {
        self.d_tag()
            .map(|d| format!("{}:{}:{d}", self.kind, self.pubkey))
    }

    pub fn expires_at(&self) -> Option<u64> {
        // 値のない expiration タグの後ろに正しいものがあっても拾えるよう、読めるものを探す
        self.tag_values("expiration").find_map(|v| v.parse().ok())
    }

    /// 指定した名前のタグの、最初の値
    pub fn tag_values<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a str> {
        self.tags
            .iter()
            .filter_map(move |tag| match tag.as_slice() {
                [n, value, ..] if n == name => Some(value.as_str()),
                _ => None,
            })
    }

    /// tags 表に入れるタグ（名前, 値）。多すぎて入れないときは None
    pub fn indexed_tags(&self) -> Option<BTreeSet<(&str, &str)>> {
        let tags: BTreeSet<_> = self
            .tags
            .iter()
            .filter_map(|tag| match tag.as_slice() {
                [name, value, ..] if is_tag_letter(name) => Some((name.as_str(), value.as_str())),
                _ => None,
            })
            .collect();
        (tags.len() <= MAX_INDEXED_TAGS).then_some(tags)
    }
}

pub fn is_expired(expires_at: Option<u64>, now: u64) -> bool {
    expires_at.is_some_and(|at| at <= now)
}

pub fn is_tag_letter(name: &str) -> bool {
    name.len() == 1 && name.as_bytes()[0].is_ascii_alphabetic()
}

pub fn is_hex(s: &str, len: usize) -> bool {
    s.len() == len && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use nostr::prelude::{EventBuilder, FinalizeEvent, Keys, Kind, Tag, Timestamp};
    use serde_json::json;

    pub fn sign(keys: &Keys, kind: u16, created_at: u64, tags: &[&[&str]]) -> Event {
        let tags = tags.iter().map(|t| Tag::parse(t.iter().copied()).unwrap());
        let event = EventBuilder::new(Kind::from(kind), "content")
            .tags(tags)
            .custom_created_at(Timestamp::from(created_at))
            .finalize(keys)
            .unwrap();
        serde_json::from_str(&event.as_json()).unwrap()
    }

    const NOW: u64 = 1_700_000_000;

    #[test]
    fn parse_checks_id_and_signature() {
        let keys = Keys::generate();
        let event = sign(&keys, 1, NOW, &[&["t", "a"]]);
        let value = serde_json::to_value(&event).unwrap();
        assert_eq!(Event::parse(&value).unwrap(), event);

        let with = |key: &str, v: serde_json::Value| {
            let mut value = value.clone();
            value[key] = v;
            Event::parse(&value)
        };
        assert!(with("content", json!("tampered")).is_err());
        assert!(with("sig", json!(sign(&keys, 1, NOW, &[]).sig)).is_err());
        assert!(with("id", json!(event.id.to_uppercase())).is_err());
        assert!(with("created_at", json!(-1)).is_err());
        assert!(with("tags", json!("x")).is_err());
        // 余分な項目は捨てる
        assert_eq!(with("extra", json!(1)).unwrap(), event);
    }

    #[test]
    fn check_rejects_what_the_relay_does_not_keep() {
        let keys = Keys::generate();
        let owner = keys.public_key().to_hex();
        let check = |kind, at, tags: &[&[&str]]| {
            sign(&keys, kind, at, tags)
                .check(&owner, NOW)
                .map_err(|e| e.split(':').next().unwrap())
        };
        assert_eq!(check(1, NOW, &[]), Ok(()));
        assert_eq!(check(1, 0, &[]), Ok(()));
        assert_eq!(check(1, NOW + 900, &[]), Ok(()));
        assert_eq!(check(1, NOW + 901, &[]), Err("invalid"));
        assert_eq!(check(1, NOW, &[&["-"]]), Err("blocked"));
        assert_eq!(check(62, NOW, &[]), Err("blocked"));
        let expiration = |at: u64| check(1, NOW, &[&["expiration", &at.to_string()]]);
        assert_eq!(expiration(NOW), Err("invalid"));
        assert_eq!(expiration(NOW + 1), Ok(()));
        let other = sign(&Keys::generate(), 1, NOW, &[]);
        assert!(
            other
                .check(&owner, NOW)
                .unwrap_err()
                .starts_with("restricted:")
        );
    }

    #[test]
    fn d_tag_depends_on_kind() {
        let keys = Keys::generate();
        let d = |kind| {
            sign(&keys, kind, NOW, &[&["d", "x"], &["d", "y"]])
                .d_tag()
                .map(str::to_owned)
        };
        for kind in [0, 3, 10_000, 19_999] {
            assert_eq!(d(kind).as_deref(), Some(""));
        }
        assert_eq!(d(30_000).as_deref(), Some("x"));
        assert_eq!(d(39_999).as_deref(), Some("x"));
        for kind in [1, 5, 9_999, 20_000, 29_999, 40_000] {
            assert_eq!(d(kind), None);
        }
        assert_eq!(sign(&keys, 30_000, NOW, &[]).d_tag(), Some(""));
    }

    #[test]
    fn only_a_limited_number_of_letter_tags_is_indexed() {
        let tags = |n: usize| Event {
            id: String::new(),
            pubkey: String::new(),
            created_at: 0,
            kind: 3,
            tags: (0..n)
                .map(|i| vec!["p".into(), i.to_string(), "relay".into()])
                .chain([
                    vec!["p".into(), "0".into()],
                    vec!["title".into(), "x".into()],
                ])
                .collect(),
            content: String::new(),
            sig: String::new(),
        };
        assert_eq!(tags(100).indexed_tags().unwrap().len(), 100);
        assert!(tags(101).indexed_tags().is_none());
    }
}
