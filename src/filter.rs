//! REQ のフィルタ（NIP-01）

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::event::{Event, is_hex, is_tag_letter};
use crate::limits::MAX_LIMIT;

/// このリレーのイベントはすべてオーナーのものなので、`authors` は読むときに片づけて、ここには持たない。
/// 購読として attachment に保存するので、項目名は短くする
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Filter {
    #[serde(rename = "i", default, skip_serializing_if = "Option::is_none")]
    pub ids: Option<Vec<String>>,
    #[serde(rename = "k", default, skip_serializing_if = "Option::is_none")]
    pub kinds: Option<Vec<u64>>,
    #[serde(rename = "t", default, skip_serializing_if = "BTreeMap::is_empty")]
    pub tags: BTreeMap<String, Vec<String>>,
    #[serde(rename = "s", default, skip_serializing_if = "Option::is_none")]
    pub since: Option<u64>,
    #[serde(rename = "u", default, skip_serializing_if = "Option::is_none")]
    pub until: Option<u64>,
    /// 保存済みのイベントを返すときだけ使う
    #[serde(skip)]
    pub limit: Option<usize>,
}

impl Filter {
    /// 何にも一致しないとわかったフィルタは None にする。
    /// `authors` にオーナーがいないとき（空の配列を含む）や、ほかの条件が空の配列のとき
    pub fn parse(value: &Value, owner: &str) -> Result<Option<Self>, String> {
        let Value::Object(fields) = value else {
            return Err("invalid: filter must be an object".into());
        };
        let mut filter = Self::default();
        let mut possible = true;
        for (key, value) in fields {
            match key.as_str() {
                "ids" => {
                    let ids = hex_list(key, value)?;
                    possible &= !ids.is_empty();
                    filter.ids = Some(ids);
                }
                "authors" => possible &= hex_list(key, value)?.iter().any(|a| a == owner),
                "kinds" => {
                    let mut kinds: Vec<u64> = list(key, value)?;
                    kinds.sort_unstable();
                    kinds.dedup();
                    possible &= !kinds.is_empty();
                    filter.kinds = Some(kinds);
                }
                "since" => filter.since = Some(number(key, value)?),
                "until" => filter.until = Some(number(key, value)?),
                "limit" => {
                    let limit = usize::try_from(number(key, value)?).unwrap_or(MAX_LIMIT);
                    filter.limit = Some(limit.min(MAX_LIMIT));
                }
                _ => match key.strip_prefix('#') {
                    Some(name) if is_tag_letter(name) => {
                        let mut values: Vec<String> = list(key, value)?;
                        values.sort_unstable();
                        values.dedup();
                        possible &= !values.is_empty();
                        filter.tags.insert(name.to_owned(), values);
                    }
                    _ => {
                        let key: String = key.chars().take(32).collect();
                        return Err(format!("unsupported: unknown filter field {key:?}"));
                    }
                },
            }
        }
        Ok(possible.then_some(filter))
    }

    pub fn matches(&self, event: &Event) -> bool {
        self.ids.as_ref().is_none_or(|ids| ids.contains(&event.id))
            && self.matches_kind(event.kind)
            && self.since.is_none_or(|since| event.created_at >= since)
            && self.until.is_none_or(|until| event.created_at <= until)
            && self.matches_tags(event)
    }

    pub fn matches_kind(&self, kind: u16) -> bool {
        let kind = u64::from(kind);
        self.kinds
            .as_ref()
            .is_none_or(|kinds| kinds.contains(&kind))
    }

    pub fn matches_tags(&self, event: &Event) -> bool {
        self.tags.iter().all(|(name, wanted)| {
            event
                .tag_values(name)
                .any(|value| wanted.iter().any(|w| w == value))
        })
    }
}

fn list<T: serde::de::DeserializeOwned>(key: &str, value: &Value) -> Result<Vec<T>, String> {
    Vec::deserialize(value).map_err(|_| format!("invalid: {key} must be a list of valid values"))
}

fn hex_list(key: &str, value: &Value) -> Result<Vec<String>, String> {
    let mut items: Vec<String> = list(key, value)?;
    if !items.iter().all(|item| is_hex(item, 64)) {
        return Err(format!("invalid: {key} must be 64-character lowercase hex"));
    }
    items.sort_unstable();
    items.dedup();
    Ok(items)
}

fn number(key: &str, value: &Value) -> Result<u64, String> {
    value
        .as_u64()
        .ok_or_else(|| format!("invalid: {key} must be a non-negative integer"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::event::tests::sign;
    use nostr::prelude::Keys;
    use serde_json::json;

    fn parse(value: Value) -> Result<Option<Filter>, String> {
        Filter::parse(&value, &"a".repeat(64))
    }

    #[test]
    fn empty_lists_and_other_authors_never_match() {
        for key in ["ids", "authors", "kinds", "#t"] {
            assert_eq!(parse(json!({ key: [] })), Ok(None), "{key}");
        }
        assert_eq!(parse(json!({ "authors": ["b".repeat(64)] })), Ok(None));
        let both = json!({ "authors": ["b".repeat(64), "a".repeat(64)] });
        assert_eq!(parse(both), Ok(Some(Filter::default())));
    }

    #[test]
    fn rejects_unknown_and_malformed_fields() {
        let prefix = |v| parse(v).unwrap_err().split(':').next().unwrap().to_owned();
        assert_eq!(prefix(json!({ "search": "x" })), "unsupported");
        assert_eq!(prefix(json!({ "#ab": ["x"] })), "unsupported");
        for bad in [
            json!([]),
            json!({ "ids": ["abc"] }),
            json!({ "authors": "x" }),
            json!({ "kinds": ["1"] }),
            json!({ "kinds": [-1] }),
            json!({ "#e": [1] }),
            json!({ "since": "1" }),
            json!({ "until": 1.5 }),
            json!({ "limit": -1 }),
        ] {
            assert_eq!(prefix(bad.clone()), "invalid", "{bad}");
        }
        assert_eq!(
            parse(json!({ "limit": 9999 })).unwrap().unwrap().limit,
            Some(500)
        );
    }

    #[test]
    fn conditions_are_combined_with_and() {
        let event = sign(&Keys::generate(), 1, 100, &[&["t", "x", "y"], &["e", "z"]]);
        let matches = |v| parse(v).unwrap().is_some_and(|f| f.matches(&event));
        assert!(matches(json!({})));
        assert!(matches(
            json!({ "ids": [event.id], "kinds": [0, 1], "#t": ["w", "x"], "#e": ["z"] })
        ));
        assert!(!matches(json!({ "#t": ["x"], "#e": ["other"] })));
        // 値として見るのは最初の値だけ
        assert!(!matches(json!({ "#t": ["y"] })));
        assert!(!matches(json!({ "kinds": [2] })));
        // since と until は、ちょうどの時刻を含む
        assert!(matches(json!({ "since": 100, "until": 100 })));
        assert!(!matches(json!({ "since": 101 })));
        assert!(!matches(json!({ "until": 99 })));
    }
}
